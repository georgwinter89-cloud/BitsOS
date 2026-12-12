//! Wave 62: a paste between two Wayland programs of different rooms passes through bitscomp, so a path in it can
//! take the receiving room's form (`clip_rooms`). Smithay hands a program's paste straight to the copying program
//! and offers the selection only to the program with the keyboard, when the keyboard comes to it. Right after
//! that offer, a program of the other room gets bitscomp's own offer of the same kinds instead (as EINGABE's
//! private paste does, `desk_paste`); what it reads of a text kind bitscomp fetches from the owner into a pipe of
//! its own, converts on a thread (B4) and writes on; every other kind (images, file lists) goes straight to the
//! owner. Both offers come in one flush, so the program only ever takes bitscomp's. The form is chosen when the
//! program reads, by the room of the window with the keyboard then: a program with windows in both rooms keeps
//! bitscomp's offer when the keyboard goes to its other window (Smithay offers nothing new to the same program),
//! and a paste there passes unchanged.

use std::io::PipeReader;
use std::os::fd::OwnedFd;

use laufwerke::Form;

use smithay::reexports::wayland_server::protocol::wl_data_offer::{self, WlDataOffer};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, Resource};
use smithay::wayland::selection::SelectionTarget;
use smithay::wayland::selection::data_device::{
    SelectionRequestError, current_data_device_selection_userdata, request_data_device_client_selection,
};

use crate::clip_read as cr;
use crate::settings_write::wipe_bytes;
use crate::state::App;
use crate::xsel::TRANSFER_IDLE;

/// An offer's mark: the owner it was made for.
pub struct Relay {
    generation: u64,
}

impl App {
    /// Smithay has just offered the clipboard to the program with the keyboard (on `focused`): if it was copied in
    /// the other room and offers text, the program gets bitscomp's offer instead. The surface is given, not asked
    /// of the keyboard: Smithay calls `focus_changed` with the keyboard held, and asking it there never returns.
    pub(crate) fn clip_relay(&mut self, focused: Option<&WlSurface>) {
        let Some(s) = focused else { return };
        let to = self.surface_room(s);
        if !self.clip.mimes.iter().any(|m| self.clip_form(m, to).is_some()) || !self.clip_owned() {
            return;
        }
        // A surface whose program has just ended: there is nobody to offer to.
        let Ok(client) = self.dh.get_client(s.id()) else { return };
        let generation = self.clip.generation;
        for d in crate::desk_paste::devices(&self.dh, &client) {
            let offer = match client.create_resource::<WlDataOffer, Relay, App>(&self.dh, d.version(), Relay { generation }) {
                Ok(o) => o,
                Err(e) => {
                    crate::report::error("clip.relay_failed", e);
                    continue;
                }
            };
            d.data_offer(&offer);
            for m in &self.clip.mimes {
                offer.offer(m.clone());
            }
            d.selection(Some(&offer));
        }
    }

    /// Whether the clipboard has an owner now: Smithay drops a selection whose program ended without telling.
    /// It is asked for a kind the owner does not offer: Smithay refuses that before it asks the owner, so the
    /// owner hears nothing of it and the answer is only whether there is a selection.
    fn clip_owned(&self) -> bool {
        let (_r, w) = match std::io::pipe() {
            Ok(p) => p,
            Err(e) => {
                crate::report::error("clip.relay_failed", e);
                return false;
            }
        };
        let probe = unoffered(&self.clip.mimes);
        !matches!(request_data_device_client_selection(&self.seat, probe, OwnedFd::from(w)), Err(SelectionRequestError::NoSelection))
    }

    fn relay_receive(&mut self, r: &Relay, mime: String, fd: OwnedFd) {
        if r.generation != self.clip.generation {
            // An earlier owner's offer: the pipe ends empty, as Smithay's offer of a replaced selection does.
            return;
        }
        let Some(form) = self.clip_form_pasting(&mime) else { return self.clip_fetch(mime, fd) };
        let (rd, w) = match std::io::pipe() {
            Ok(p) => p,
            Err(e) => return crate::report::error("clip.relay_failed", e),
        };
        self.clip_fetch(mime, OwnedFd::from(w));
        crate::report::spawn("bitscomp-clip-relay", move || pass(rd, fd, form));
    }

    /// The clipboard as `mime` into `fd`: a Wayland program's source writes it, else bitscomp's own copy or its
    /// X bridge for an X program (`xwayland::send_selection`).
    fn clip_fetch(&mut self, mime: String, fd: OwnedFd) {
        if current_data_device_selection_userdata(&self.seat).is_some() {
            return crate::xwayland::send_selection(self, SelectionTarget::Clipboard, mime, fd);
        }
        if let Err(e) = request_data_device_client_selection(&self.seat, mime, fd) {
            // The owner went or never had the kind since the offer: the pipe ends empty.
            cr::log(&format!("a paste across rooms found no owner: {e}"));
        }
    }
}

/// A kind none of `mimes` is: the empty one, longer if an owner offers that too.
fn unoffered(mimes: &[String]) -> String {
    let mut kind = String::new();
    while mimes.contains(&kind) {
        kind.push('?');
    }
    kind
}

/// The owner's text from `rd` on to the program's `fd`, a path in it in `form`. A text longer than any path
/// (`laufwerke::PATH_TEXT_MAX`) is no path: it goes on as it comes, so bitscomp holds no more of a paste than
/// that however much the owner gives (as a paste straight between two programs, it has no size of its own); an
/// owner that stops giving for the X bridge's `TRANSFER_IDLE` is given up (both are a program's paste).
fn pass(rd: PipeReader, fd: OwnedFd, form: Form) {
    let mut out = match cr::writer(fd) {
        Ok(f) => f,
        Err(e) => return crate::report::failed("clip.write_failed", "clipboard pipe", &e),
    };
    // Room for the longest path and one more read: the head never moves, so no copy of the text is left unwiped.
    let mut head = Vec::with_capacity(laufwerke::PATH_TEXT_MAX + 16 * 1024);
    let (mut long, mut wrote) = (false, Ok(()));
    let read = cr::pull(rd, TRANSFER_IDLE, None, |piece| {
        wrote = if long {
            cr::give_on(&mut out, piece)
        } else {
            head.extend_from_slice(piece);
            if head.len() <= laufwerke::PATH_TEXT_MAX {
                return true;
            }
            long = true;
            let w = cr::give_on(&mut out, &head);
            wipe_bytes(&mut head);
            w
        };
        wrote.is_ok()
    });
    let wrote = match read {
        Ok(()) if long => wrote,
        Ok(()) => {
            let mut data = crate::clip_rooms::across(Some(form), std::mem::take(&mut head));
            let w = cr::give_on(&mut out, &data);
            wipe_bytes(&mut data);
            w
        }
        // Passed on already: the program has a text cut short, which the journal says.
        Err(why) if long => {
            crate::report::warn("clip.relay_cut", &format!("why={why:?}"));
            Ok(())
        }
        Err(why) => {
            cr::log(&format!("a paste across rooms got nothing more from the clipboard's owner ({why:?})"));
            Ok(())
        }
    };
    wipe_bytes(&mut head);
    crate::report::written("clip.write_failed", "clipboard pipe", wrote);
}

impl Dispatch<WlDataOffer, Relay> for App {
    fn request(app: &mut App, _: &Client, _: &WlDataOffer, req: wl_data_offer::Request, data: &Relay, _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        if let wl_data_offer::Request::Receive { mime_type, fd } = req {
            app.relay_receive(data, mime_type, fd);
        }
    }
}

#[cfg(test)]
#[path = "clip_relay_tests.rs"]
mod tests;

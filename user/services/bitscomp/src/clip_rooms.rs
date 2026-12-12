//! Wave 62 (plan/spec/windows-raeume.md step 56): a path copied in one room and pasted in the other takes the
//! receiving room's form, by laufwerke's one conversion (`paste_path`: the whole text one path of the drive map,
//! else unchanged). The copy's room is kept here when the clipboard gets a new owner: the room of the window with
//! the keyboard then (Smithay takes a Wayland program's selection only from that one, and an X program copies
//! with the keyboard too). The receiving room is the room of the window that pastes, the window with the
//! keyboard (a Ctrl+V reaches only that one); the assistant's line has no window and takes the shown room.
//! bitscomp's own copy has no room and is never converted; nor is anything but UTF-8 text: a file list's URIs
//! (`text/uri-list`, the GNOME type) and Latin-1 STRING stay as they are.

use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use laufwerke::{Built, Form};

use crate::room::RoomKind;
use crate::state::App;

/// The X names of the text kinds a path is converted in (atoms: their case is part of the name). A STRING asked
/// of a Wayland program is Latin-1 and passes.
const X_TEXTS: [&str; 2] = ["UTF8_STRING", "TEXT"];

/// Whether a paste as `mime` is UTF-8 text, the kind a path is converted in: an X name of `X_TEXTS`, or
/// `text/plain` with no charset (UTF-8 on Wayland; bitscomp's X bridge turns an X owner's STRING into UTF-8 for
/// it) or with the charset UTF-8. A MIME type's names and its charset are compared without case, and blanks may
/// stand around `;` and `=` (RFC 2045 5.1), as programs spell it `text/plain;charset=UTF-8` or with a space too.
fn is_text(mime: &str) -> bool {
    if X_TEXTS.contains(&mime) {
        return true;
    }
    let (ty, param) = match mime.split_once(';') {
        Some((t, p)) => (t, Some(p)),
        None => (mime, None),
    };
    if !ty.trim().eq_ignore_ascii_case("text/plain") {
        return false;
    }
    let Some(param) = param else { return true };
    let Some((name, value)) = param.split_once('=') else { return false };
    let value = value.trim();
    let value = match value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        Some(quoted) => quoted,
        None => value,
    };
    name.trim().eq_ignore_ascii_case("charset") && (value.eq_ignore_ascii_case("utf-8") || value.eq_ignore_ascii_case("utf8"))
}

/// The clipboard's current owner as far as the rooms need it.
#[derive(Default)]
pub struct ClipOwner {
    /// The room it was copied in (None: bitscomp's own copy, no owner, or no window had the keyboard).
    pub from: Option<RoomKind>,
    /// The kinds the selection offers (a Wayland program's, an X program's through the bridge, bitscomp's own).
    pub mimes: Vec<String>,
    /// Counts the owners: an offer made for an earlier one gives nothing (`clip_relay`).
    pub generation: u64,
}

/// The form a paste from room `from` into room `to` converts a path to; None: no conversion (one room, or a
/// side whose room is not known).
pub fn paste_form(from: Option<RoomKind>, to: Option<RoomKind>) -> Option<Form> {
    match (from?, to?) {
        (RoomKind::Windows, RoomKind::BitsOs) => Some(Form::Linux),
        (RoomKind::BitsOs, RoomKind::Windows) => Some(Form::Windows),
        (RoomKind::BitsOs, RoomKind::BitsOs) | (RoomKind::Windows, RoomKind::Windows) => None,
    }
}

/// `data` with its path in `form` (`built`: the drive map as it was read). A map that cannot be read is
/// reported and the text passes as it is; bytes that are no UTF-8 are no path.
fn convert(built: bitsfiles::Result<Built>, form: Form, data: Vec<u8>) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(&data) else { return data };
    let map = match built {
        Ok(b) => b.map,
        Err(e) => {
            crate::report::error("clip.no_drive_map", e);
            return data;
        }
    };
    match laufwerke::paste_path(&map, form, text) {
        Some(path) => {
            let mut old = data;
            crate::settings_write::wipe_bytes(&mut old);
            path.into_bytes()
        }
        None => data,
    }
}

/// `data` as the receiving room takes it; the drive map is read now, so a stick plugged in since is known.
pub fn across(form: Option<Form>, data: Vec<u8>) -> Vec<u8> {
    match form {
        Some(f) => convert(bitsfiles::room_map(&laufwerke::Layout::bitsos()), f, data),
        None => data,
    }
}

impl App {
    /// The clipboard has a new owner (`mimes` empty: none), copied in room `from`: the room of the window with
    /// the keyboard for a program's copy, none for bitscomp's own copy or no owner.
    pub(crate) fn clip_owner(&mut self, from: Option<RoomKind>, mimes: Vec<String>) {
        self.clip.from = from;
        self.clip.mimes = mimes;
        self.clip.generation += 1;
    }

    /// The form a paste of the clipboard as `mime` into room `to` converts a path to.
    pub(crate) fn clip_form(&self, mime: &str, to: Option<RoomKind>) -> Option<Form> {
        paste_form(self.clip.from, to).filter(|_| is_text(mime))
    }

    /// The form a program's paste as `mime` converts a path to: the program pasting has the keyboard (an X
    /// program through the bridge, `xsel_serve`, and a Wayland program through bitscomp's offer, `clip_relay`).
    pub(crate) fn clip_form_pasting(&self, mime: &str) -> Option<Form> {
        self.clip_form(mime, self.focus_room())
    }

    /// The room of the window with the keyboard.
    pub(crate) fn focus_room(&self) -> Option<RoomKind> {
        let s = self.seat.get_keyboard()?.current_focus()?;
        self.surface_room(&s)
    }

    /// The room of the window `s` belongs to (its own surface, a subsurface or a popup of it).
    pub(crate) fn surface_room(&self, s: &WlSurface) -> Option<RoomKind> {
        let w = self.window_of_surface(s)?;
        Some(self.room_kind(self.room_holding(&w)?))
    }
}

#[cfg(test)]
#[path = "clip_rooms_tests.rs"]
mod tests;

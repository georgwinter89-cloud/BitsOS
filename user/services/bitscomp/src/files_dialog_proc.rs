//! Wave 62: the file dialog's part of the file view's process (`bitscomp page dateien dialog [bitsos]`): the
//! request from bitscomp begins the dialog in its view, the window's size is shared between the view and the
//! foot, the pointer and the keys go to the dialog's parts first, its engine work runs off the loop, and its one
//! answer goes to bitscomp before the process ends (the window goes with it). The window's close is a cancel.

use std::path::PathBuf;
use std::time::Duration;

use smithay::input::keyboard::Keysym as K;

use super::Proc;
use crate::files_dialog::{Dialog, DialogCmd, DialogDone, Found, Request};
use crate::files_engine::Done;
use crate::files_input::Mods;
use crate::files_model::{Cmd, View};
use crate::files_wire::ToDesk;
use crate::files_wl::In;
use crate::room::RoomKind;

/// The page's word for a dialog, right after `dateien` (`bitscomp page dateien dialog bitsos`).
pub const DIALOG_WORD: &str = "dialog";

/// The look's words after `dialog`, when the page is a dialog.
pub fn dialog_of(rest: &[String]) -> Option<&[String]> {
    match rest {
        [w, more @ ..] if w == DIALOG_WORD => Some(more),
        _ => None,
    }
}

/// What a path is, for the dialog (a link counts as what it leads to: a link to a folder is gone into).
pub fn check(p: &std::path::Path) -> Result<Found, String> {
    match std::fs::metadata(p) {
        Ok(m) if m.is_dir() => Ok(Found::Folder),
        Ok(_) => Ok(Found::File),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match std::fs::symlink_metadata(p) {
            // A link that leads nowhere is still a name that exists: it is asked about, never written over.
            Ok(_) => Ok(Found::File),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Found::Nothing),
            Err(e) => Err(format!("{}: {e}", p.display())),
        },
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// The view's size for a window `win` logical px big: the foot's rows take the bottom.
pub fn view_size(view: &View, win: (i32, i32)) -> (i32, i32) {
    let (Some(d), Some(g)) = (view.dialog.as_deref(), view.geo.as_ref()) else { return win };
    let rows = crate::files_dialog_layout::rows_of(view.bits.is_some(), d).len();
    let k = crate::files_layout::Metrics::new(g).per_logical();
    let foot = (crate::files_dialog_layout::foot_h(rows) / k.max(f32::EPSILON)).ceil() as i32;
    (win.0, (win.1 - foot).max(0))
}

/// A key into the dialog first, then the view's look; the name field's edits count as typed.
pub fn key(view: &mut View, key: (K, &str, Mods, Duration)) -> Vec<Cmd> {
    if let Some(out) = view.dialog_key(key.0) {
        return out;
    }
    let before = view.dialog.as_ref().map(|d| d.name.text().to_string());
    let out = super::bits::look_key(view, key);
    if let Some(d) = view.dialog.as_deref_mut()
        && before.as_deref() != Some(d.name.text())
    {
        d.typed = true;
    }
    out
}

impl Proc {
    /// The request came: the dialog begins in its view, titled as the program asked (a blank title: the look's).
    pub(super) fn dialog_begin(&mut self, req: Request, look: RoomKind) {
        if self.view.dialog.is_some() {
            return eprintln!("bitscomp files: a second request for one dialog is not taken (id {})", req.id);
        }
        let last = match crate::files_dialog_last::read(&self.view.home, &req.program) {
            Ok(l) => l,
            Err(e) => {
                crate::report::warn("files.dialog_last_unread", &e);
                None
            }
        };
        let mut d = Dialog::new(req, look);
        d.win = self.view.size;
        self.wl.title_tail = "";
        self.wl.set_title(&crate::files_dialog_words::title(&d));
        let cmds = self.view.dialog_start(d, last);
        self.dialog_size(self.view.size);
        self.run(cmds);
    }

    /// The window's size: the view gets it less the foot.
    pub(super) fn dialog_size(&mut self, win: (i32, i32)) {
        if let Some(d) = self.view.dialog.as_deref_mut() {
            d.win = win;
        }
        self.view.size = view_size(&self.view, win);
        self.view.wheel(0.0);
    }

    /// What the dialog takes of an input event before the view; None: the view's.
    pub(super) fn dialog_input(&mut self, ev: &In) -> Option<Vec<Cmd>> {
        self.view.dialog.as_ref()?;
        match ev {
            In::Size(w, h) => {
                self.dialog_size((*w, *h));
                Some(Vec::new())
            }
            In::Motion(x, y) => {
                let (x, y) = self.design(*x, *y)?;
                if self.view.dialog_motion(x, y) {
                    self.view.pointer = (x, y);
                    self.view.hover = None;
                    return Some(Vec::new());
                }
                None
            }
            In::Button { button, pressed, .. } => {
                let (x, y) = self.view.pointer;
                if *pressed { self.view.dialog_press(x, y, *button) } else { self.view.dialog_release(x, y, *button) }
            }
            In::Close => Some(self.view.dialog_cancel()),
            _ => None,
        }
    }

    pub(super) fn dialog_cmd(&mut self, c: DialogCmd) {
        match c {
            DialogCmd::Check(paths, why) => self.spawn("check", move || {
                let found = paths.into_iter().map(|p| {
                    let r = check(&p);
                    (p, r)
                });
                Done::Dialog(Box::new(DialogDone::Checked(why, found.collect())))
            }),
            DialogCmd::Types => {
                let home = self.view.home.clone();
                self.spawn("types", move || {
                    let dirs = bitsfiles::data_dirs_of_env(&home);
                    Done::Dialog(Box::new(DialogDone::Types(crate::files_dialog_types::Types::read(&dirs).map_err(|e| e.kind.to_string()))))
                })
            }
            DialogCmd::Send(a) => self.dialog_send(a),
        }
    }

    pub(super) fn dialog_done(&mut self, d: DialogDone) -> Vec<Cmd> {
        match d {
            DialogDone::Checked(why, found) => self.view.dialog_checked(why, found),
            DialogDone::Types(r) => {
                match r {
                    Ok(t) => {
                        if let Some(d) = self.view.dialog.as_deref_mut() {
                            d.types = Some(t);
                        }
                    }
                    Err(e) => self.view.note = Some(format!("Die Dateitypen ließen sich nicht lesen, der Filter zeigt keine Dateien nach Typ: {e}")),
                }
                Vec::new()
            }
        }
    }

    /// The answer to bitscomp; a choice keeps the folder for the program's next dialog. The process ends with it.
    fn dialog_send(&mut self, a: crate::files_dialog::Answer) {
        if a.chosen.is_some()
            && let Some(folder) = self.view.folder().map(PathBuf::from)
            && let Some(program) = self.view.dialog.as_ref().map(|d| d.req.program.clone())
            && let Err(e) = crate::files_dialog_last::write(&self.view.home, &program, &folder)
        {
            crate::report::warn("files.dialog_last_unwritten", &e);
        }
        match &a.chosen {
            Some(c) => eprintln!("bitscomp files: dialog {} answered: {} paths chosen", a.id, c.paths.len()),
            None => eprintln!("bitscomp files: dialog {} answered: cancelled", a.id),
        }
        self.send(&ToDesk::Answer(a));
        self.quit = true;
    }

    /// The dialog's parts to bitscomp when they changed (beside the view's look).
    pub(super) fn dialog_send_look(&mut self) {
        let Some(look) = self.view.dialog_look() else { return };
        if self.dialog_sent.as_ref() != Some(&look) {
            self.send(&ToDesk::Dialog(Box::new(look.clone())));
            self.dialog_sent = Some(look);
        }
    }
}

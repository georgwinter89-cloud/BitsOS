//! STB: the sudo dialogs on the `App` side (model and look: `sudo_dialog`). The first-start page opens when the
//! installer's hello says no sudo password is set; its password goes to bitsinstall (`install_link::password`),
//! which keeps the hash. A settings page whose change settingsd refused as `needs_root` asks for the password and
//! hands the change to the root helper (`sudo_helper`). Both live in the installer's overlay: nothing covers or
//! answers them but Georg's real keyboard and mouse.

use smithay::input::keyboard::Keysym;

use crate::install_link as link;
use crate::settings_write::{Ask, Done, NEEDS_ROOT};
use crate::state::App;
use crate::sudo_dialog::{PStep, Purpose, PwDialog, WRONG};
use crate::sudo_helper::{Outcome, RootDone};

pub const SET: &str = "Das sudo-Passwort ist festgelegt.";
pub const NO_PASSWORD: &str = "Nicht geändert: es ist noch kein sudo-Passwort festgelegt (BitsOS fragt beim Start danach).";

impl App {
    /// The installer's hello: `Some(false)` opens the first-start page (unless a dialog is up already).
    pub(crate) fn sudo_first(&mut self, password: Option<bool>) {
        if password != Some(false) || self.install.pw.is_some() {
            return;
        }
        self.cancel_pointer_modes();
        self.address_end();
        self.page_edit_end();
        self.install.pw = Some(PwDialog::new(Purpose::First));
        self.install_note("no sudo password yet: the first-start page asks for one".into());
        self.install_changed();
    }

    /// settingsd refused a page's change as root's: the password dialog for exactly that change.
    pub(crate) fn sudo_root_ask(&mut self, pid: u32, a: Ask) {
        if self.install.shown() || self.sudo_helper.is_none() {
            let why = if self.sudo_helper.is_none() { "no sudo helper" } else { "another dialog is up" };
            self.install_note(format!("root change of page {pid} not asked: {why}"));
            return self.page_done(Done { pid, ok: false, key: Some(a.key.clone()), text: NEEDS_ROOT.into(), ask: None });
        }
        let what = match &a.to {
            mcpreg::Json::Null => format!("„{}“ auf den Standard zurück.", a.key),
            v => format!("„{}“ auf {}.", a.key, v),
        };
        self.cancel_pointer_modes();
        self.address_end();
        self.page_edit_end();
        self.install.pw = Some(PwDialog::new(Purpose::Root { pid, req: a.req, key: a.key, what }));
        self.install_changed();
    }

    pub(crate) fn pw_key(&mut self, sym: Keysym) {
        let origin = self.input_origin;
        let Some(d) = self.install.pw.as_mut() else { return };
        let s = d.key(sym, origin);
        self.pw_step(s, "key");
    }

    pub(crate) fn pw_press(&mut self) {
        let origin = self.input_origin;
        let full = self.area_full();
        let (x, y) = (self.pointer.x, self.pointer.y);
        let Some(d) = self.install.pw.as_mut() else { return };
        let h = crate::sudo_dialog::hit(full, d, x, y);
        let s = d.click(h, origin);
        self.pw_step(s, "click");
    }

    pub(crate) fn pw_motion(&mut self) -> bool {
        let full = self.area_full();
        let (x, y) = (self.pointer.x, self.pointer.y);
        let Some(d) = self.install.pw.as_mut() else { return false };
        let h = crate::sudo_dialog::hit(full, d, x, y);
        std::mem::replace(&mut d.hover, h) != h
    }

    fn pw_step(&mut self, s: PStep, how: &str) {
        match s {
            PStep::Stay(changed) => self.needs_frame |= changed,
            PStep::Ignored => self.install_note(format!("injected {how} on the sudo password dialog ignored")),
            PStep::Cancel => {
                let Some(d) = self.install.pw.take() else { return };
                self.install_changed();
                match d.purpose {
                    Purpose::First => self.install_note("first-start page closed (later); the next start asks again".into()),
                    Purpose::Root { pid, key, .. } => self.page_done(Done { pid, ok: false, key: Some(key), text: NEEDS_ROOT.into(), ask: None }),
                }
            }
            PStep::Submit(pw) => {
                let Some(d) = self.install.pw.as_ref() else { return };
                match d.purpose.clone() {
                    Purpose::First => {
                        if !self.install_send(&link::password(pw.secret(), "physical")) {
                            self.pw_refused("Kein Installer verbunden: das Passwort ist nicht gesetzt.");
                        }
                    }
                    Purpose::Root { pid, req, .. } => {
                        let sent = match self.sudo_helper.as_ref() {
                            Some(h) => h.send(pid, req, pw),
                            None => Err(String::from("no sudo helper in this session")),
                        };
                        if let Err(why) = sent {
                            self.install_note(format!("sudo helper not started: {why}"));
                            self.pw_refused("Die Änderung konnte nicht gestartet werden.");
                        }
                    }
                }
                self.needs_frame = true;
            }
        }
    }

    /// The dialog stays, its fields cleared, with `why` under them.
    fn pw_refused(&mut self, why: &str) {
        if let Some(d) = self.install.pw.as_mut() {
            d.clear(why);
            self.needs_frame = true;
        }
    }

    /// bitsinstall's answer to the first password.
    pub(crate) fn sudo_first_answer(&mut self, set: Result<(), String>) {
        if !self.install.pw.as_ref().is_some_and(|d| d.purpose == Purpose::First) {
            return;
        }
        match set {
            Ok(()) => {
                self.install.pw = None;
                self.install_note("the first sudo password is set".into());
                self.notice(SET);
                self.install_changed();
            }
            Err(why) => {
                self.install_note(format!("first sudo password refused: {why}"));
                self.pw_refused(&format!("Nicht gesetzt: {why}"));
            }
        }
    }

    /// The root helper ended.
    pub(crate) fn sudo_done(&mut self, m: RootDone) {
        let open = self.install.pw.as_ref().is_some_and(|d| matches!(d.purpose, Purpose::Root { pid, .. } if pid == m.pid));
        let key = match self.install.pw.as_ref().map(|d| &d.purpose) {
            Some(Purpose::Root { key, .. }) => Some(key.clone()),
            _ => None,
        };
        let done = match m.outcome {
            Outcome::WrongPassword if open => return self.pw_refused(WRONG),
            Outcome::WrongPassword => Done { pid: m.pid, ok: false, key, text: WRONG.into(), ask: None },
            Outcome::NoPassword => Done { pid: m.pid, ok: false, key, text: NO_PASSWORD.into(), ask: None },
            Outcome::Answer(d) => d,
            Outcome::Failed(why) => {
                self.install_note(format!("sudo helper failed: {why}"));
                Done { pid: m.pid, ok: false, key, text: "Nicht geändert: sudo hat nicht geantwortet.".into(), ask: None }
            }
        };
        if open {
            self.install.pw = None;
            self.install_changed();
        }
        self.page_done(done);
    }
}

#[cfg(test)]
#[path = "sudo_app_tests.rs"]
mod tests;

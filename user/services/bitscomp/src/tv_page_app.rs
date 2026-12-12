//! Wave 70 (TB): the page "Fernseher-Sperre" in bitscomp: it asks fritzd for `devices` and `probe` when it opens,
//! on each of fritzd's state lines and on "Neu abfragen", sends `trust` for "Neu vertrauen", and writes the user, the
//! password and the chosen TV through settingsd (the password as a secret, bound to the user shown when it was
//! typed). As on the pages "KI" and "Aktualisieren", the password's field takes only Georg's own input.

use mcpreg::Json;

use crate::page::{Kind, Part};
use crate::page_kind::PageKind;
use crate::settings_write::{Hidden, Req, wipe};
use crate::state::App;
use crate::tv;
use crate::tv_link::Op;
use crate::tv_page::{self as tp, ASK_KEY, CERT_KEY, Keys, PASSWORD_KEY, TV_KEY, USER_KEY};

/// The page's name in the journal.
const AREA: &str = "fernseher";

impl App {
    fn tvp_open(&self) -> bool {
        self.pages.by_pid.values().any(|s| s.kind == PageKind::TvBlock)
    }

    /// fritzd's devices and the box's line again: None while asked, the reason at once when nothing can ask.
    fn tvp_ask(&mut self) {
        self.tv.page.devices = self.tv_send(Op::Devices, tv::request("devices")).err().map(Err);
        self.tv.page.probe = self.tv_send(Op::Probe, tv::request("probe")).err().map(Err);
        self.tvp_refresh();
    }

    pub fn tvp_opened(&mut self) {
        self.tvp_ask();
    }

    /// fritzd sent a state line (its state changed, or it took new settings, as a login stored while no TV is
    /// chosen, which leaves the state as it was): an open page asks again.
    pub(crate) fn tvp_changed(&mut self) {
        if self.tvp_open() {
            self.tvp_ask();
        }
    }

    pub(crate) fn tvp_answer(&mut self, op: Op, r: Result<Json, String>) {
        let d = &mut self.tv.page;
        match op {
            Op::Devices => d.devices = Some(r.and_then(|j| tv::devices(&j))),
            Op::Probe => d.probe = Some(r.and_then(|j| tv::probe(&j))),
            Op::Trust => {
                let ok = r.is_ok();
                d.trust = Some(r.map(|_| ()));
                if ok && let Err(why) = self.tv_send(Op::Probe, tv::request("probe")) {
                    self.tv.page.probe = Some(Err(why));
                }
            }
            Op::Block | Op::Free | Op::Looking => {}
        }
        self.tvp_refresh();
    }

    fn tvp_keys(&self) -> Keys<'_> {
        let v = &self.settings;
        Keys {
            user: v.text(USER_KEY).unwrap_or(""),
            password: v.stored(PASSWORD_KEY),
            tv: v.text(TV_KEY).unwrap_or(""),
            state: self.tv.state.as_ref(),
        }
    }

    pub fn tvp_refresh(&mut self) {
        let b = tp::build(&self.tv.page, &self.tvp_keys());
        if b != self.tv.built {
            self.tv.built = b;
            self.needs_frame = true;
        }
    }

    /// The rows as the page shows them now: the keys' values as settingsd says them this moment.
    pub fn tvp_now(&self) -> crate::ki::Built {
        let mut b = self.tv.built.clone();
        let fresh = tp::build(&self.tv.page, &self.tvp_keys());
        for key in [USER_KEY, PASSWORD_KEY, TV_KEY] {
            if let (Some(i), Some(j)) = (b.row_of(key), fresh.row_of(key)) {
                b.values[i] = fresh.values[j].clone();
            }
        }
        b
    }

    pub fn tvp_act(&mut self, pid: u32, part: Part) {
        let rows = &self.tv.built.model.rows;
        let row = |r: usize| rows.get(r).cloned();
        match part {
            Part::Undo => self.page_send(pid, Req::UNDO),
            Part::DialogCancel => self.page_dialog_close(pid, false),
            Part::DialogOk => self.page_dialog_close(pid, true),
            Part::Field(r) => match row(r).map(|x| x.kind) {
                Some(Kind::Field { .. }) => {
                    let now = self.tvp_now().values.get(r).cloned().unwrap_or_default();
                    self.page_edit_begin(pid, part, now);
                }
                Some(Kind::Secret { .. }) if self.page_real(pid, AREA, "typing the password") => {
                    self.page_edit_begin(pid, part, String::new())
                }
                _ => {}
            },
            Part::Pill(r, o) => {
                if let Some(crate::page::Row { key, kind: Kind::Pills { opts, .. }, .. }) = row(r)
                    && let Some((mac, name)) = opts.get(o)
                {
                    eprintln!("bitscomp: fernseher: {key} -> {name}");
                    self.page_send(pid, Req::set(&key, Json::str(mac)));
                }
            }
            Part::Button(r, _) => match row(r).map(|x| x.key).as_deref() {
                Some(CERT_KEY) => {
                    if self.page_real(pid, AREA, "trusting the certificate anew") {
                        self.tv.page.trust = self.tv_send(Op::Trust, tv::request("trust")).err().map(Err);
                        self.tvp_refresh();
                    }
                }
                Some(ASK_KEY) => self.tvp_ask(),
                _ => {}
            },
            _ => {}
        }
    }

    /// Enter in row `r`'s field.
    pub(crate) fn tvp_commit(&mut self, pid: u32, r: usize, text: String) {
        let Some(row) = self.tv.built.model.rows.get(r).cloned() else { return wipe(text) };
        match row.kind {
            Kind::Secret { .. } => {
                let value = Hidden::new(text.trim().to_string());
                wipe(text);
                if value.is_empty() {
                    return self.page_say(pid, "Nichts eingetippt: am Passwort wurde nichts geändert.", false);
                }
                if !self.page_real(pid, AREA, "storing the password") {
                    return;
                }
                let user = self.settings.text(USER_KEY).unwrap_or("").to_string();
                eprintln!("bitscomp: fernseher: the password goes to settingsd (bound to the user shown)");
                self.page_send(
                    pid,
                    Req::Secret { key: row.key, value, whilst: vec![(USER_KEY.into(), Json::str(&user))] },
                );
            }
            Kind::Field { .. } => self.page_commit_field(pid, r, &text),
            _ => {}
        }
    }

    pub fn tvp_report(&self) -> String {
        let said = |o: Option<bool>| o.map_or("asking", |ok| if ok { "ok" } else { "error" });
        let p = &self.tv.page;
        format!(
            " fernseher devices={} probe={} link={}",
            said(p.devices.as_ref().map(Result::is_ok)),
            said(p.probe.as_ref().map(Result::is_ok)),
            self.tv.link.is_some()
        )
    }
}

#[cfg(test)]
#[path = "tv_page_app_tests.rs"]
mod tests;

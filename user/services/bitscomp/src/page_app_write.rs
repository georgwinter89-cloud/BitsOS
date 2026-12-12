//! WY-5b: the settings pages' changes on their way to settingsd and its answers (split from page_app in wave 60,
//! when the file view's page kind made that file grow): every change passes `page_set` (a confirm key asks
//! first, WY-10), `page_send` hands it to the one writer, `page_done` says settingsd's answer on the page.

use mcpreg::Json;

use crate::page::FAVOURITES;
use crate::page_app::label;
use crate::page_kind::PageKind;
use crate::settings_write::{Ask, Done, Req};
use crate::state::App;

impl App {
    pub(crate) fn page_say(&mut self, pid: u32, text: impl Into<String>, error: bool) {
        if let Some(s) = self.pages.by_pid.get_mut(&pid) {
            s.msg = Some((text.into(), error));
            self.needs_frame = true;
        }
    }

    pub(crate) fn page_send(&mut self, pid: u32, r: Req) {
        if !self.settings_live {
            return self.page_say(pid, "Der Einstellungsdienst antwortet nicht: nichts geändert.", true);
        }
        let real = self.pages.real;
        let sent = self.settings_writer.as_ref().is_some_and(|w| w.send_by_hand(pid, r.clone(), real));
        if sent {
            eprintln!("bitscomp: settings page asks settingsd: {}", crate::settings_write::logged_line(&r));
            self.pages.busy += 1;
            if self.pages.busy > 1 {
                // The one before is still on its way: the click is kept, and the page says it waits.
                eprintln!("bitscomp: settings page: {} changes wait for settingsd", self.pages.busy);
                self.page_say(pid, format!("Wartet auf den Einstellungsdienst ({} offen) …", self.pages.busy), false);
            }
        } else {
            self.page_say(pid, "Änderungen sind gerade nicht möglich.", true);
        }
    }

    /// Every change of the page passes here: a confirm key opens the dialog instead (WY-10).
    pub(crate) fn page_set(&mut self, pid: u32, key: &str, value: Json) {
        if self.page_model.rows.iter().any(|r| r.key == key && r.confirm) {
            let req = Req::Set { key: key.into(), value: value.clone(), confirmed: true };
            return self.page_ask(pid, Ask { req, key: key.into(), to: value, root: false });
        }
        self.page_send(pid, Req::set(key, value));
    }

    pub(crate) fn page_set_favs(&mut self, pid: u32, v: Vec<String>) {
        self.page_set(pid, FAVOURITES, Json::str(&v.join(", ")));
    }

    /// settingsd answered a change of the page `d.pid`.
    pub fn page_done(&mut self, d: Done) {
        // WY-5c: the answer to a fold of a side bar (no page asked).
        if d.pid == crate::desk::DESK_PID {
            if self.assist_set_done(&d) {
                return;
            }
            if !d.ok {
                self.fold_refused(d.key.as_deref().unwrap_or("?"));
            }
            return;
        }
        if d.pid == crate::page_anim_app::LIST_PID {
            return self.anim_list_done(d);
        }
        if d.pid == crate::assist_menu_app::PID {
            return self.assist_menu_done(d);
        }
        // GM-6c: the sofa mode's Einstellungen.
        if d.pid == crate::sofa_settings::SOFA_PID {
            return self.sofa_set_done(d);
        }
        self.pages.busy = self.pages.busy.saturating_sub(1);
        // STB: a system setting: the sudo password, then the root helper sends it again.
        if let Some(a) = d.ask.clone().filter(|a| a.root) {
            // Still on its way: the helper's answer comes back through `page_done` as this one's.
            self.pages.busy += 1;
            return self.sudo_root_ask(d.pid, a);
        }
        // settingsd wants a confirmation the page did not know of (an undo, or a row list from before): ask.
        if let Some(a) = d.ask.clone().filter(|a| !a.key.is_empty()) {
            return self.page_ask(d.pid, a);
        }
        // CL-5: by who asked, not by the page that is left: the page "KI" may have closed while its add or
        // removal was on its way.
        if self.page_kind(d.pid) == PageKind::Ki || (!self.pages.by_pid.contains_key(&d.pid) && self.ki_waits(d.pid)) {
            return self.ki_done(d);
        }
        // WY-SET: the answers to a consolidated row's keys are said under its name.
        let joined = self.pages.by_pid.get_mut(&d.pid).and_then(|s| {
            let (name, left) = s.answers_as.as_mut()?;
            let name = name.clone();
            *left = left.saturating_sub(1);
            if *left == 0 {
                s.answers_as = None;
            }
            Some(name)
        });
        let text = match &d.key {
            Some(_) if d.ok && joined.is_some() => format!("{}: {}", joined.unwrap_or_default(), d.text),
            // settingsd's own sentence that begins with the key (CL-5: a stored key binds a provider's address).
            Some(k) if !d.ok && d.text.starts_with(k.as_str()) => d.text.clone(),
            Some(k) => {
                let short = self.page_model.rows.iter().find(|r| r.key == *k).map(|r| r.short.clone()).unwrap_or_else(|| label(self, k));
                format!("{short}: {}", d.text)
            }
            None => d.text.clone(),
        };
        self.page_say(d.pid, text, !d.ok);
    }
}

//! bitspkgd's answer to one request of the page, by what was asked (`Model::on` has taken its request and read
//! `ok` and the German reason).

use std::time::Instant;

use mcpreg::Json;

use super::{Hit, Installed, Model, Update, What, arr, line, n, s, strs, text, valid_name};
use crate::pkg_client::Job;

impl Model {
    /// One arm per kind of request; what it starts next.
    pub(super) fn answered(&mut self, what: What, reply: &Json, ok: bool, why: String, now: Instant) -> Vec<Job> {
        match what {
            What::Status => {
                self.last_check = reply.get("last_check").and_then(Json::as_i64);
                self.updates_found = reply.get("updates_found").and_then(Json::as_i64);
                self.features = ok.then(|| strs(reply, "features"));
            }
            What::List(g) | What::Check(_, g) if g != self.era => {}
            What::List(_) if ok => return self.listed(reply, now),
            What::List(_) => self.say(format!("Liste der Programme: {why}"), true),
            What::Sources => self.sources_line = if ok { text::sources_line(arr(reply, "sources")) } else { None },
            What::Refresh => return self.refreshed(reply, ok, &why, now),
            What::Search(seq) if seq != self.seq => {}
            What::Search(_) if ok => self.searched(reply),
            What::Search(_) => self.search_failed(reply, &why),
            What::Plan(action, name) => self.planned(action, &name, reply, ok, &why),
            What::PlanFile(_) => self.planned_file(reply, ok, &why),
            What::Do(action, name) => return self.done(action, &name, reply, ok, &why, now),
            What::Check(name, _) => self.checked(name, reply, ok, why),
            What::Rollback(name) => return self.rolled_back(&name, reply, ok, &why, now),
            What::Info(name) if ok => self.info_answered(name, reply),
            What::Space(name) if ok => self.space_answered(name, reply),
            What::Facts(name) if ok => self.facts_answered(name, reply),
            What::Info(_) | What::Space(_) | What::Facts(_) => self.events.push(format!("programme: details: {why}")),
            What::Clean(name) => return self.cleaned(name, reply, ok, why, now),
        }
        Vec::new()
    }

    /// The installed list: kept, and every installed program asked for its update.
    fn listed(&mut self, reply: &Json, now: Instant) -> Vec<Job> {
        self.listed = true;
        self.installed = arr(reply, "programs")
            .iter()
            .map(|p| Installed {
                name: s(p, "name"),
                current: p.get("current").and_then(Json::as_str).map(String::from),
                previous: p.get("previous").and_then(Json::as_str).map(String::from),
                versions: strs(p, "versions"),
                from_file: p.get("from_file").and_then(Json::as_bool),
                clash: p.get("clash").and_then(Json::as_str).map(String::from),
            })
            .collect();
        self.updates.retain(|u| self.installed.iter().any(|i| i.name == u.name));
        self.check_failed.retain(|(n, _)| self.installed.iter().any(|i| i.name == *n));
        let era = self.era;
        let names: Vec<String> = self
            .installed
            .iter()
            .filter(|i| i.current.is_some() && valid_name(&i.name))
            .map(|i| i.name.clone())
            .filter(|n| !self.pending.iter().any(|p| p.what == What::Check(n.clone(), era)))
            .collect();
        self.check_failed.retain(|(n, _)| !names.contains(n));
        names.iter().map(|n| self.job(What::Check(n.clone(), era), line("plan", vec![("action", Json::str("update")), ("name", Json::str(n))]), now)).collect()
    }

    /// "Jetzt prüfen" ended: on success a new generation and the lists again.
    fn refreshed(&mut self, reply: &Json, ok: bool, why: &str, now: Instant) -> Vec<Job> {
        if ok {
            self.era += 1;
            self.checked_at = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                Ok(d) => Some(d.as_secs() as i64),
                // A clock before 1970: the page shows no time of the check.
                Err(e) => {
                    crate::report::error("programme.no_check_time", e);
                    None
                }
            };
            let bad = n(reply, "refused");
            let t = if bad > 0 { format!("Paketquellen geladen; {bad} abgelehnt (Signatur oder Spiegel): siehe „Quellen und Platz“.") } else { "Paketquellen geladen.".to_string() };
            self.events.push(format!("programme: sources refreshed ({bad} refused)"));
            self.say(t, bad > 0);
            return self.refresh(now);
        }
        self.say(format!("Prüfung fehlgeschlagen: {why}"), true);
        Vec::new()
    }

    fn searched(&mut self, reply: &Json) {
        self.hits = arr(reply, "hits")
            .iter()
            .map(|h| Hit {
                repo: s(h, "repo"),
                name: s(h, "name"),
                version: s(h, "version"),
                desc: s(h, "desc"),
                rust: h.get("rust").and_then(Json::as_bool) == Some(true),
                size: h.get("isize").and_then(Json::as_u64),
            })
            .collect();
        self.more = n(reply, "more") as usize;
        let notes = strs(reply, "notes");
        self.search_note = if notes.is_empty() { String::new() } else { format!("Nicht durchsucht, weil noch nicht geladen: {}.", notes.join(", ")) };
        self.search_line = match (&self.sources_line, self.hits.is_empty()) {
            (_, false) => String::new(),
            (Some(l), true) => l.clone(),
            (None, true) => format!("Nichts gefunden für „{}“.", self.query.trim()),
        };
    }

    fn search_failed(&mut self, reply: &Json, why: &str) {
        self.hits.clear();
        self.search_note.clear();
        self.search_line = if s(reply, "message").contains("keine Quelle geladen") {
            "Noch keine Paketquelle geladen: „Jetzt prüfen“ unter Aktualisierungen lädt sie (braucht Netz).".into()
        } else {
            format!("Suche: {why}")
        };
    }

    /// One program's update check: its update in the list, or why it could not be checked.
    fn checked(&mut self, name: String, reply: &Json, ok: bool, why: String) {
        self.updates.retain(|u| u.name != name);
        if !ok {
            self.check_failed.push((name, why));
            return;
        }
        let changed = arr(reply, "changed").len();
        if ok && changed > 0 && reply.get("installable").and_then(Json::as_bool) != Some(false) {
            self.updates.push(Update {
                name,
                version: s(reply, "version"),
                summary: s(reply, "summary"),
                parts: changed,
                plan_id: reply.get("plan_id").and_then(Json::as_str).map(String::from),
            });
            self.updates.sort_by(|a, b| a.name.cmp(&b.name));
        }
    }

    fn rolled_back(&mut self, name: &str, reply: &Json, ok: bool, why: &str, now: Instant) -> Vec<Job> {
        if ok {
            self.era += 1;
            let report = strs(reply, "report");
            let t = format!("{name}: zurück auf {} (vorher {}).", s(reply, "to"), s(reply, "from"));
            self.events.push(format!("programme: rollback {name} from {} to {}", s(reply, "from"), s(reply, "to")));
            self.say(report.first().map_or(t.clone(), |r| format!("{t} {r}")), false);
            let mut jobs = self.refresh(now);
            jobs.extend(self.detail(name, now));
            return jobs;
        }
        self.events.push(format!("programme: rollback {name} refused: {why}"));
        self.say(format!("{name}: nicht zurückgestellt: {why}"), true);
        Vec::new()
    }

    fn info_answered(&mut self, name: String, reply: &Json) {
        let d = self.details.entry(name).or_default();
        if let Some(r) = reply.get("repo") {
            d.repo = Some(s(r, "repo")).filter(|x| !x.is_empty()).or(d.repo.take());
        }
        if let Some(i) = reply.get("installed") {
            let o = i.get("origin");
            d.signer = o.map(|o| s(o, "signer")).filter(|x| !x.is_empty()).or(d.signer.take());
            d.repo = o.map(|o| s(o, "repo")).filter(|x| !x.is_empty()).or(d.repo.take());
            let p = strs(i, "permissions");
            if !p.is_empty() {
                d.permissions = p;
            }
        }
    }

    fn space_answered(&mut self, name: String, reply: &Json) {
        if let Some(p) = arr(reply, "programs").iter().find(|p| s(p, "name") == name) {
            let d = self.details.entry(name).or_default();
            d.own = p.get("own").and_then(Json::as_u64);
            d.shared = p.get("shared").and_then(Json::as_u64);
            d.data = p.get("data").and_then(Json::as_u64);
        }
    }

    fn facts_answered(&mut self, name: String, reply: &Json) {
        let d = self.details.entry(name).or_default();
        d.dates = arr(reply, "versions").iter().map(|v| (s(v, "version"), v.get("time").and_then(Json::as_i64).unwrap_or(0))).collect();
        if let Some(o) = arr(reply, "origins").first() {
            d.repo = d.repo.take().or(Some(s(o, "repo")).filter(|x| !x.is_empty()));
            d.key = Some(s(o, "key")).filter(|x| !x.is_empty());
            d.signer = d.signer.take().or(Some(s(o, "packager")).filter(|x| !x.is_empty()));
        }
        let p = strs(reply, "permissions");
        if d.permissions.is_empty() {
            d.permissions = p;
        }
    }

    fn cleaned(&mut self, name: String, reply: &Json, ok: bool, why: String, now: Instant) -> Vec<Job> {
        if ok {
            self.say(format!("{name}: Cache geleert ({} frei).", text::bytes(n(reply, "freed"))), false);
            return vec![self.job(What::Space(name.clone()), line("space", vec![("name", Json::str(&name))]), now)];
        }
        let t = if s(reply, "error") == "bad_request" { "das kann die Programmverwaltung noch nicht".to_string() } else { why };
        self.say(format!("{name}: Cache nicht geleert: {t}"), true);
        Vec::new()
    }
}

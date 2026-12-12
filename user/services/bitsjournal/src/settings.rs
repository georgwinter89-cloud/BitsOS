//! The `journal.*` settings (V2-PLAN §1a "all of it settings"), registered with settingsd by bitsjournal as
//! their owner (op `register`, CL-1) and read every minute; without settingsd the defaults hold, so the journal
//! never stops because the registry is away (bitssnap's pattern, user/tools/bitssnap/src/settings.rs).

use settingsd::json::Json;
use settingsd::owned::{self, IntKey};

pub const SOCKET: &str = "/run/bitsos/settings.sock";
pub const OWNER: &str = "bitsjournal";

/// (key, min, max, default, German, English); `journal.enabled` is the one bool.
const INTS: &[IntKey] = &[
    ("journal.keep_days", 1, 3650, 60, "So viele Tage bleiben Ereignisse und Messwerte im Journal", "Days the journal keeps events and metrics"),
    ("journal.max_mb", 8, 1_048_576, 256, "So viele MB darf das Journal auf /data höchstens belegen (die ältesten gehen zuerst)", "Most MB the journal may take on /data (the oldest go first)"),
    ("journal.metrics_s", 2, 3600, 60, "Messwerte im Journal: ein Mittelwert alle so viele Sekunden", "Metrics in the journal: one mean every this many seconds"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub keep_days: u64,
    pub max_mb: u64,
    pub metrics_s: u64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { enabled: true, keep_days: 60, max_mb: 256, metrics_s: 60 }
    }
}

impl Settings {
    pub fn keep_s(&self) -> u64 {
        self.keep_days * 86_400
    }
    pub fn max_bytes(&self) -> u64 {
        self.max_mb << 20
    }
    /// Segment size: an eighth of the budget (so retention by size frees in small steps), 64 KiB to 8 MiB.
    pub fn seg_max(&self) -> u64 {
        (self.max_bytes() / 8).clamp(64 << 10, 8 << 20)
    }

    /// One key's value; a value of another type than registered keeps the old one and is the error.
    pub fn set(&mut self, key: &str, v: &Json) -> Result<(), String> {
        match key {
            "journal.enabled" => self.enabled = owned::bool_value(key, v)?,
            "journal.keep_days" => self.keep_days = owned::int_value(INTS, key, v)?,
            "journal.max_mb" => self.max_mb = owned::int_value(INTS, key, v)?,
            "journal.metrics_s" => self.metrics_s = owned::int_value(INTS, key, v)?,
            _ => {}
        }
        Ok(())
    }
}

pub fn register_request() -> String {
    let mut keys = vec![owned::bool_key("journal.enabled", true, "Das Journal hebt Ereignisse und Messwerte auf /data auf (Wochen zurück)", "The journal keeps events and metrics on /data (weeks back)")];
    keys.extend(INTS.iter().map(owned::int_key));
    owned::register(OWNER, keys)
}

/// The current values (registered first when settingsd does not know them). The note says why the defaults
/// (or what was read) are used; the list holds the values of another type than registered.
pub fn load(sock: &str) -> (Settings, Option<String>, Vec<String>) {
    let mut s = Settings::default();
    let mut bad = Vec::new();
    let rest: Vec<&str> = INTS.iter().map(|k| k.0).collect();
    let note = owned::load(sock, &register_request, "journal.enabled", &rest, &[], &mut |k, v| {
        if let Err(e) = s.set(k, v) {
            bad.push(e);
        }
    });
    (s, note, bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_parses_as_settingsd_reads_it() {
        let j = settingsd::json::parse(&register_request()).unwrap();
        let Some(Json::Arr(keys)) = j.get("keys") else { panic!("no keys") };
        assert_eq!(keys.len(), 4);
        for k in keys {
            let d = settingsd::key::KeyDef::from_json(k, OWNER).unwrap_or_else(|e| panic!("{e}: {}", k.to_text()));
            assert!(d.name.starts_with("journal."));
        }
    }

    #[test]
    fn values_are_clamped_and_defaults_hold() {
        let mut s = Settings::default();
        assert_eq!((s.keep_s(), s.max_bytes(), s.seg_max()), (60 * 86_400, 256 << 20, 8 << 20));
        s.set("journal.max_mb", &Json::Int(1)).unwrap();
        s.set("journal.keep_days", &Json::Int(i64::MAX)).unwrap();
        s.set("journal.enabled", &Json::Bool(false)).unwrap();
        let e = s.set("journal.metrics_s", &Json::Str("x".into())).unwrap_err();
        assert!(e.starts_with("journal.metrics_s: not a number"), "{e}");
        assert_eq!((s.max_mb, s.keep_days, s.enabled, s.metrics_s), (8, 3650, false, 60));
        assert_eq!(s.seg_max(), 1 << 20);
        let (d, why, bad) = load("/nonexistent/settings.sock");
        assert_eq!(d, Settings::default());
        assert!(why.is_some() && bad.is_empty());
    }
}

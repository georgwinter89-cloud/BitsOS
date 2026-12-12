//! The `access.*` keys (registered with settingsd by bitsaccess as their owner, read every 10 s; without
//! settingsd the defaults hold) and ctxd's `context.private_roots`, which the page marks.

use settingsd::json::Json;
use settingsd::owned::{self, IntKey};

pub const SOCKET: &str = "/run/bitsos/settings.sock";

/// settingsd's socket: `SETTINGS_SOCKET` (host scenarios), else the system's.
pub fn socket() -> String {
    std::env::var("SETTINGS_SOCKET").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| SOCKET.into())
}
pub const OWNER: &str = "bitsaccess";
pub const PRIVATE_ROOTS: &str = "context.private_roots";

/// (key, min, max, default, German, English).
const INTS: &[IntKey] = &[
    ("access.keep_days", 1, 365, 30, "So viele Tage hebt „Wer hat was gemacht“ auf", "Days \"Wer hat was gemacht\" keeps"),
    ("access.max_mb", 4, 4096, 64, "So viele MB darf „Wer hat was gemacht“ auf /data höchstens belegen (die ältesten Tage gehen zuerst)", "Most MB the access log may take on /data (the oldest days go first)"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub keep_days: u64,
    pub max_mb: u64,
    /// Programs left out: paths or file names.
    pub ignore: Vec<String>,
    pub private_roots: Vec<String>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { enabled: true, keep_days: 30, max_mb: 64, ignore: Vec::new(), private_roots: Vec::new() }
    }
}

pub fn split_list(t: &str) -> Vec<String> {
    t.split(';').map(str::trim).filter(|x| !x.is_empty()).map(str::to_string).collect()
}

impl Settings {
    pub fn max_bytes(&self) -> u64 {
        self.max_mb << 20
    }

    /// Whether a program is left out (`access.ignore` names its path or its file name).
    pub fn ignored(&self, exe: &str) -> bool {
        self.ignore.iter().any(|i| i == exe || i == crate::model::program_name(exe))
    }

    /// One key's value. A value of another type than registered is the error: a number or a switch keeps its old
    /// value, a list becomes empty (what the service always did with it).
    pub fn set(&mut self, key: &str, v: &Json) -> Result<(), String> {
        match key {
            "access.enabled" => self.enabled = owned::bool_value(key, v)?,
            "access.keep_days" => self.keep_days = owned::int_value(INTS, key, v)?,
            "access.max_mb" => self.max_mb = owned::int_value(INTS, key, v)?,
            "access.ignore" | PRIVATE_ROOTS => {
                let text = owned::text_value(key, v);
                let list = text.as_ref().map_or_else(|_| Vec::new(), |t| split_list(t));
                if key == PRIVATE_ROOTS { self.private_roots = list } else { self.ignore = list }
                text?;
            }
            _ => {}
        }
        Ok(())
    }
}

pub fn register_request() -> String {
    let mut keys = vec![owned::bool_key(
        "access.enabled",
        true,
        "BitsOS merkt sich, welches Programm welche Ordner, Geräte und Netzadressen benutzt hat (bleibt auf diesem Rechner)",
        "BitsOS notes which program used which folders, devices and network addresses (stays on this machine)",
    )];
    keys.extend(INTS.iter().map(owned::int_key));
    keys.push(
        Json::obj()
            .with("key", "access.ignore")
            .with("schema", Json::obj().with("type", "text").with("max_bytes", 4096i64))
            .with("default", "")
            .with("text", owned::text("Programme, die „Wer hat was gemacht“ nicht aufschreibt (Name oder Pfad, mehrere mit ; trennen)", "Programs the access log leaves out (name or path, separate several with ;)")),
    );
    owned::register(OWNER, keys)
}

/// The current values (registered first when settingsd does not know them). The note says why defaults (or what
/// was read) are used; the list holds the values of another type than registered (see `Settings::set`).
pub fn load(sock: &str) -> (Settings, Option<String>, Vec<String>) {
    let mut s = Settings::default();
    let mut bad = Vec::new();
    let rest: Vec<&str> = INTS.iter().map(|k| k.0).chain(["access.ignore", PRIVATE_ROOTS]).collect();
    // ctxd's key is missing while ctxd never ran: no private folders known yet.
    let note = owned::load(sock, &register_request, "access.enabled", &rest, &[PRIVATE_ROOTS], &mut |k, v| {
        if let Err(e) = s.set(k, v) {
            bad.push(e);
        }
    });
    (s, note, bad)
}

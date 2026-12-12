//! fritzd's settings in settingsd (plan/spec/tv-block.md 4.1), owner `fritzd` (the program /bin/fritzd): the box
//! user, its password (`safety: secret`: settingsd gives it in clear to this program alone) and the TV's MAC.
//! Registered when settingsd does not know them, read at start and after every change a watch reports.

use crate::core::Config;
use crate::tr64::Login;
use mcpreg::Json;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub const SOCKET: &str = "/run/bitsos/settings.sock";
pub const OWNER: &str = "fritzd";
pub const USER: &str = "fritz.user";
pub const PASSWORD: &str = "fritz.password";
pub const TV: &str = "fritz.tv";

/// `SETTINGS_SOCKET` or settingsd's socket (bitsbench and the `settings` command take the same variable).
pub fn socket() -> String {
    std::env::var("SETTINGS_SOCKET").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| SOCKET.into())
}

fn text(de: &str, en: &str) -> Json {
    Json::obj(vec![("de", Json::str(de)), ("en", Json::str(en))])
}

fn key(name: &str, max: u32, de: &str, en: &str, secret: bool) -> Json {
    let mut k = vec![
        ("key", Json::str(name)),
        ("schema", Json::obj(vec![("type", Json::str("text")), ("max_bytes", Json::Num(f64::from(max)))])),
        ("default", Json::str("")),
        ("text", text(de, en)),
    ];
    if secret {
        k.push(("safety", Json::str("secret")));
    }
    Json::obj(k)
}

pub fn register_request() -> String {
    let keys = vec![
        key(USER, 64, "Fritzbox-Benutzer für die Fernseher-Sperre", "FRITZ!Box user for the TV block", false),
        key(PASSWORD, 128, "Kennwort dieses Fritzbox-Benutzers", "Password of that FRITZ!Box user", true),
        key(
            TV,
            17,
            "Der Fernseher (seine MAC-Adresse in der Fritzbox)",
            "The TV (its MAC address in the FRITZ!Box)",
            false,
        ),
    ];
    Json::obj(vec![("op", Json::str("register")), ("owner", Json::str(OWNER)), ("keys", Json::Arr(keys))]).to_string()
}

fn ask(sock: &str, req: &str) -> Result<Json, String> {
    let s = UnixStream::connect(sock).map_err(|e| format!("{sock}: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
    let mut w = s.try_clone().map_err(|e| e.to_string())?;
    writeln!(w, "{req}").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s).take(1 << 20).read_line(&mut line).map_err(|e| e.to_string())?;
    Json::parse(line.trim()).map_err(|e| format!("settingsd answered {line:?}: {e}"))
}

/// One value; a secret asked as its owner.
fn get(sock: &str, name: &str) -> Result<Json, String> {
    let mut req = vec![("op", Json::str("get")), ("key", Json::str(name))];
    if name == PASSWORD {
        req.push(("owner", Json::str(OWNER)));
    }
    ask(sock, &Json::obj(req).to_string())
}

fn value(sock: &str, name: &str) -> Result<String, String> {
    let a = get(sock, name)?;
    if a.get("ok").and_then(Json::as_bool) != Some(true) {
        return Err(format!("{name}: {a}"));
    }
    a.get("value").and_then(Json::as_str).map(str::to_string).ok_or_else(|| format!("{name}: no text value in {a}"))
}

/// A MAC as the box writes it (`AA:BB:CC:00:11:22`), or None.
pub fn mac(s: &str) -> Option<String> {
    let s = s.trim().to_ascii_uppercase().replace('-', ":");
    let ok = s.len() == 17 && s.split(':').all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()));
    ok.then_some(s)
}

/// The settings now, registered first when settingsd does not know them. A failure is the config's problem (shown
/// in the grey state), never a guessed login.
pub fn read(sock: &str) -> Config {
    match read_all(sock) {
        Ok(c) => c,
        Err(e) => Config { login: None, tv: None, problem: Some(format!("Die Einstellungen sind nicht lesbar ({e})")) },
    }
}

fn read_all(sock: &str) -> Result<Config, String> {
    let first = get(sock, USER)?;
    if first.get("error").and_then(Json::as_str) == Some("unknown_key") {
        let r = ask(sock, &register_request())?;
        if r.get("ok").and_then(Json::as_bool) != Some(true) {
            return Err(format!("settingsd refused the fritz.* keys: {r}"));
        }
    }
    let user = value(sock, USER)?;
    let password = value(sock, PASSWORD)?;
    let tv_text = value(sock, TV)?;
    let tv = mac(&tv_text);
    let problem = (!tv_text.trim().is_empty() && tv.is_none()).then(|| format!("„{tv_text}“ ist keine MAC-Adresse"));
    let login = (!user.trim().is_empty()).then(|| Login { user: user.trim().to_string(), password });
    Ok(Config { login, tv, problem })
}

/// Watches `fritz.*` and calls `changed` for every change, and once after each (re)connect; returns when the
/// watch ends (the caller connects again after its back-off).
pub fn watch(sock: &str, changed: &dyn Fn()) -> Result<(), String> {
    let s = UnixStream::connect(sock).map_err(|e| format!("{sock}: {e}"))?;
    let mut w = s.try_clone().map_err(|e| e.to_string())?;
    writeln!(w, "{}", Json::obj(vec![("op", Json::str("watch")), ("prefix", Json::str("fritz."))]))
        .map_err(|e| e.to_string())?;
    let mut rd = BufReader::new(s);
    let mut line = String::new();
    rd.read_line(&mut line).map_err(|e| e.to_string())?;
    let hello = Json::parse(line.trim()).map_err(|e| format!("settingsd answered {line:?}: {e}"))?;
    if hello.get("ok").and_then(Json::as_bool) != Some(true) {
        return Err(format!("settingsd refused the watch: {hello}"));
    }
    changed();
    loop {
        line.clear();
        if rd.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("settingsd ended the watch".into());
        }
        changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The registration settingsd's own parser reads: three text keys, the password the only secret.
    #[test]
    fn the_registration_reads_and_only_the_password_is_secret() {
        let r = Json::parse(&register_request()).unwrap();
        let keys = r.get("keys").and_then(Json::as_array).unwrap();
        let names: Vec<_> = keys.iter().map(|k| k.get("key").and_then(Json::as_str).unwrap()).collect();
        assert_eq!(names, [USER, PASSWORD, TV]);
        let secret: Vec<_> = keys
            .iter()
            .filter(|k| k.get("safety").and_then(Json::as_str) == Some("secret"))
            .map(|k| k.get("key").and_then(Json::as_str).unwrap())
            .collect();
        assert_eq!(secret, [PASSWORD]);
        for k in keys {
            let def = settingsd::json::parse(&k.to_string()).unwrap();
            let d = settingsd::key::KeyDef::from_json(&def, OWNER).unwrap_or_else(|e| panic!("{e}: {k}"));
            d.validate().unwrap();
        }
    }

    /// A MAC is taken in the box's form, also with dashes or lowercase; anything else is no MAC.
    #[test]
    fn macs() {
        assert_eq!(mac("aa-bb-cc-00-11-22").as_deref(), Some("AA:BB:CC:00:11:22"));
        assert_eq!(mac(" AA:BB:CC:00:11:22 ").as_deref(), Some("AA:BB:CC:00:11:22"));
        assert_eq!(mac("AA:BB:CC:00:11"), None);
        assert_eq!(mac("192.168.100.30"), None);
    }
}

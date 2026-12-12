//! PK-2: a package's settings keys in settingsd (CL-1). Install registers the current version's keys; removal
//! registers the keys of every version still on disk once more (settingsd only forgets values of keys it knows,
//! and after a reboot it knows none of a package's keys until they are registered: their values wait as
//! orphans, CL-1) and then unregisters `app.<name>.` with `forget`, which also drops the values, the
//! file lines and the journal entries. One JSON line per request on settingsd's socket (settingsd/src/proto.rs).
//!
//! settingsd binds an owner name to the one program that first registered under it (A2, `owners.rs`), and the
//! service bitspkgd registers the `pkg.*` keys at every start, so `bitspkg` belongs to /bin/bitspkgd on the
//! running system (also in the owners.list already on Georg's /data). The command line therefore hands its
//! registrations to that program (`bitspkgd settings-line`) instead of speaking under the name itself.

use crate::hooks::Hook;
use crate::manifest::{Manifest, Setting};
use settingsd::json::Json;
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The owner of every package key. settingsd hands a namespace (`app`) to its first registrant, so per-package
/// owners would lock every second package out (change request to CL: groups `app.<name>`).
pub const OWNER: &str = "bitspkg";
pub const DEFAULT_SOCKET: &str = "/run/bitsos/settings.sock";
const ANSWER_MAX: u64 = 1 << 20;
pub(crate) const SUN_PATH: usize = 108;
/// The program the owner name `bitspkg` belongs to on the running system (the service, PK-6f).
pub const SERVICE: &str = "/bin/bitspkgd";
/// The service program's command that hands one request line to settingsd and prints its answer line.
pub const RELAY: &str = "settings-line";

#[derive(Clone)]
pub struct Settings {
    pub socket: PathBuf,
    /// The program that speaks under the owner name for this process (`through`); None: this process itself.
    via: Option<PathBuf>,
}

/// settingsd's answer: ok, or its error code and message.
pub type Answer = Result<Json, (String, String)>;

impl Settings {
    /// This process speaks to settingsd at `socket` itself: the service, or a settingsd of a test's own.
    pub fn new(socket: PathBuf) -> Settings {
        Settings { socket, via: None }
    }

    /// Registrations and removals go through `exe`'s `settings-line`, so settingsd sees that program under the
    /// owner name; reads stay this process's own.
    pub fn through(socket: PathBuf, exe: PathBuf) -> Settings {
        Settings { socket, via: Some(exe) }
    }

    /// The command line's: the running system's settingsd through the service's program, any other itself.
    pub fn command_line(socket: PathBuf) -> Settings {
        if socket == Path::new(DEFAULT_SOCKET) { Settings::through(socket, SERVICE.into()) } else { Settings::new(socket) }
    }

    /// One request, one answer line. Err = settingsd not reachable or no sane answer.
    pub fn request(&self, req: &Json) -> Result<Answer, String> {
        let j = match &self.via {
            Some(exe) if owner_bound(req) => self.relayed(exe, req)?,
            _ => self.send(req)?,
        };
        if j.get("ok").and_then(Json::as_bool) == Some(true) {
            return Ok(Ok(j));
        }
        let code = j.str("error").unwrap_or("?").to_string();
        Ok(Err((code, j.str("message").unwrap_or("").to_string())))
    }

    /// One request line straight to settingsd from this process, and its answer line as it came.
    pub fn send(&self, req: &Json) -> Result<Json, String> {
        // sun_path holds 108 bytes with its NUL (linux-7.3.1/net/unix/af_unix.c:347 unix_mkname_bsd): say so
        // instead of a bare "not reachable".
        if self.socket.as_os_str().len() >= SUN_PATH {
            return Err(format!("settingsd socket path {} is longer than a Unix socket address holds ({} bytes)", self.socket.display(), SUN_PATH - 1));
        }
        crate::line::request(&self.socket, "settingsd", req, ANSWER_MAX)
    }

    /// `exe settings-line SOCKET` with the request on its stdin, its answer line on its stdout. Every wait of the
    /// child is bounded (`line::request`), so waiting for it is too.
    fn relayed(&self, exe: &Path, req: &Json) -> Result<Json, String> {
        let who = format!("{} {RELAY}", exe.display());
        let mut c = Command::new(exe)
            .arg(RELAY)
            .arg(&self.socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{who}: {e}"))?;
        let wrote = match c.stdin.take() {
            Some(mut w) => writeln!(w, "{}", req.to_text()).map_err(|e| format!("{who}: its input: {e}")),
            None => Err(format!("{who}: no input pipe")),
        };
        let o = c.wait_with_output().map_err(|e| format!("{who}: {e}"))?;
        if !o.status.success() {
            return Err(format!("{who} ended with {}: {}", o.status, String::from_utf8_lossy(&o.stderr).trim()));
        }
        wrote?;
        let line = String::from_utf8_lossy(&o.stdout);
        settingsd::json::parse(line.trim()).map_err(|e| format!("{who} answered {:?}: {e}", line.trim()))
    }

    pub fn reachable(&self) -> bool {
        self.status().is_ok()
    }

    fn status(&self) -> Result<(), String> {
        self.request(&Json::obj().with("op", "status"))?.map(|_| ()).map_err(|(c, m)| format!("settingsd answered {c}: {m}"))
    }

    pub fn register(&self, settings: &[Setting]) -> Result<(), String> {
        if settings.is_empty() {
            return Ok(());
        }
        let keys = settings.iter().map(key_json).collect();
        let req = Json::obj().with("op", "register").with("owner", OWNER).with("keys", Json::Arr(keys));
        self.request(&req)?.map(|_| ()).map_err(|(c, m)| format!("settingsd refused the keys ({c}): {m}"))
    }

    /// Unregisters `app.<name>.`; "no keys there" (unknown_key) is no error: nothing is left.
    pub fn unregister(&self, name: &str, forget: bool) -> Result<usize, String> {
        self.unregister_below(&format!("app.{name}."), forget)
    }

    /// One key or a group: settingsd's prefix is a whole key name (registry.rs `under`), never part of one.
    fn unregister_below(&self, prefix: &str, forget: bool) -> Result<usize, String> {
        let req = Json::obj().with("op", "unregister").with("owner", OWNER).with("prefix", prefix).with("forget", forget);
        match self.request(&req)? {
            Ok(j) => Ok(j.get("removed").and_then(Json::as_i64).unwrap_or(0) as usize),
            Err((c, _)) if c == "unknown_key" => Ok(0),
            Err((c, m)) => Err(format!("settingsd refused to unregister {prefix} ({c}): {m}")),
        }
    }
}

/// A request settingsd judges by the owner name's program (`owners.rs` check_owner): what goes through `via`.
pub fn owner_bound(req: &Json) -> bool {
    matches!(req.str("op"), Some("register" | "unregister")) && req.str("owner") == Some(OWNER)
}

/// A manifest key as settingsd's registration reads it (the reverse of manifest.rs setting_def).
pub fn key_json(s: &Setting) -> Json {
    let d = &s.def;
    Json::obj()
        .with("key", d.name.as_str())
        .with("schema", d.ty.describe())
        .with("default", d.default.to_json())
        .with("text", Json::obj().with("de", d.de.as_str()).with("en", d.en.as_str()))
        .with("restart", d.restart.name())
        .with("safety", d.safety.name())
}

impl Hook for Settings {
    fn what(&self) -> &'static str {
        "settings"
    }

    fn needed(&self, ms: &[Manifest]) -> bool {
        ms.iter().any(|m| !m.settings.is_empty())
    }

    fn ready(&self, ms: &[Manifest]) -> Result<(), String> {
        if self.needed(ms)
            && let Err(e) = self.status()
        {
            return Err(format!("{e}: its keys would stay behind; start settingsd (or remove with --settings none and its keys stay)"));
        }
        Ok(())
    }

    fn install(&self, m: &Manifest) -> Result<(), String> {
        self.register(&m.settings)
    }

    /// A key only another version on disk defines is unregistered with its value kept (a rollback brings it back);
    /// a key only a version this command removed defined is forgotten (registered first: after a boot settingsd
    /// would not know it). Then `cur`'s keys, re-adopting their values.
    fn current(&self, cur: &Manifest, others: &[Manifest], gone: &[Manifest]) -> Result<(), String> {
        let now: BTreeSet<&str> = cur.settings.iter().map(|s| s.def.name.as_str()).collect();
        let kept: BTreeSet<&str> = others.iter().flat_map(|m| m.settings.iter().map(|s| s.def.name.as_str())).collect();
        for k in kept.iter().filter(|k| !now.contains(*k)) {
            self.unregister_below(k, false)?;
        }
        for s in gone.iter().flat_map(|m| m.settings.iter()) {
            let k = s.def.name.as_str();
            if !now.contains(k) && !kept.contains(k) {
                self.register(std::slice::from_ref(s))?;
                self.unregister_below(k, true)?;
            }
        }
        self.register(&cur.settings)
    }

    /// Each version's keys on their own (two versions may define a key differently), then one unregister of the
    /// whole prefix. `keep` (`--keep-data`): the values stay as orphans for a later install.
    fn remove(&self, name: &str, ms: &[Manifest], keep: bool) -> Result<(), String> {
        if !self.needed(ms) && !self.reachable() {
            return Ok(());
        }
        for m in ms {
            if !keep && !m.settings.is_empty() {
                self.register(&m.settings)?;
                self.unregister(name, true)?;
            }
        }
        self.unregister(name, !keep).map(|_| ())
    }
}

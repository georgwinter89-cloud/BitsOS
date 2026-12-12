//! `bitspkgd settings-line SOCKET`: the command line's registrations under the owner name `bitspkg`, sent from
//! this program. settingsd binds an owner name to one program (A2), and this service registers the `pkg.*` keys
//! at every start, so the name is /bin/bitspkgd's; `bitspkg install` and init's `bitspkg register` run this
//! command (`bitspkg::settings::Settings::through`) instead of being refused.
//!
//! Any program may run it, and settingsd then sees /bin/bitspkgd, so it passes only what bitspkg itself sends,
//! rebuilt from the checked parts (`vet`): for everyone, a registration of `pkg.*` keys exactly as
//! repo/sources.rs defines them (what `bitspkg search` registers as uid 1000); for root only (installs, removals
//! and init's `bitspkg register`: /data/apps is root's), a registration of one package's keys under
//! `app.<name>.` and the removal of `app.<name>.` or a key below it. Never a removal of a `pkg.*` key or of a
//! wider prefix: forgetting every key under the owner name releases the name in settingsd (owners.rs), and the
//! next program to register would take it from /bin/bitspkgd for good (owners.list on /data).

use bitspkg::names::check_name;
use bitspkg::repo::sources;
use bitspkg::settings::{OWNER, Settings, key_json, owner_bound};
use settingsd::json::{self, Json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;

/// A request line at most this long (a package's keys with their texts).
const LINE_MAX: u64 = 1 << 20;

/// Reads one request line from `input`, sends it to settingsd at `socket` once `vet` passed it for this process's
/// real uid, and writes settingsd's answer line to `out`.
pub fn run(socket: &Path, input: impl Read, mut out: impl Write) -> Result<(), String> {
    let mut line = String::new();
    BufReader::new(input.take(LINE_MAX)).read_line(&mut line).map_err(|e| format!("the request line: {e}"))?;
    let req = json::parse(line.trim()).map_err(|e| format!("the request line {:?}: {e}", line.trim()))?;
    let req = vet(&req, usys::getuid() == Ok(0)).map_err(|e| format!("{e}; refused: {:?}", line.trim()))?;
    let answer = Settings::new(socket.to_path_buf()).send(&req)?;
    writeln!(out, "{}", answer.to_text()).and_then(|()| out.flush()).map_err(|e| format!("the answer line: {e}"))
}

/// The request as bitspkg sends it, or why bitspkg never sends this. `root`: the relay runs as real uid 0.
fn vet(req: &Json, root: bool) -> Result<Json, String> {
    if !owner_bound(req) {
        return Err(format!("only registrations under the owner name {OWNER} pass here"));
    }
    match req.str("op") {
        Some("unregister") => {
            let prefix = req.str("prefix").ok_or("unregister without a prefix")?;
            package_of(prefix)?;
            need_root(root, prefix)?;
            let forget = match req.get("forget") {
                None => false,
                Some(v) => v.as_bool().ok_or("forget: want true or false")?,
            };
            Ok(Json::obj().with("op", "unregister").with("owner", OWNER).with("prefix", prefix).with("forget", forget))
        }
        Some("register") => {
            let Some(Json::Arr(keys)) = req.get("keys") else { return Err("keys: want a list".into()) };
            if keys.is_empty() {
                return Err("bitspkg sends no empty registration".into());
            }
            let mut package = None;
            for k in keys {
                let name = k.str("key").ok_or("a key without its name")?;
                if name.starts_with("pkg.") {
                    pkg_key(name, k)?;
                    continue;
                }
                let p = package_of(name)?;
                need_root(root, name)?;
                if package.is_some_and(|q| q != p) {
                    return Err(format!("{name}: one registration holds the keys of one package"));
                }
                package = Some(p);
            }
            Ok(Json::obj().with("op", "register").with("owner", OWNER).with("keys", Json::Arr(keys.clone())))
        }
        other => Err(format!("op {other:?} does not change registrations")),
    }
}

fn need_root(root: bool, key: &str) -> Result<(), String> {
    if root { Ok(()) } else { Err(format!("{key}: a package's keys are root's (installs and removals)")) }
}

/// The package of `app.<name>.` or of a key or group below it.
fn package_of(key: &str) -> Result<&str, String> {
    let (n, _) = key.strip_prefix("app.").and_then(|r| r.split_once('.')).ok_or_else(|| format!("{key}: not under app.<package>."))?;
    check_name(n)?;
    Ok(n)
}

/// A `pkg.*` key exactly as repo/sources.rs defines it (type, default, texts): another definition would change
/// what Georg's settings page offers for bitspkg.
fn pkg_key(name: &str, k: &Json) -> Result<(), String> {
    let source = name.strip_prefix("pkg.sources.").and_then(|r| r.rsplit_once('.')).map(|(n, _)| n.to_string());
    if let Some(n) = &source {
        sources::check_repo_name(n)?;
    }
    match sources::keys(source.as_slice()).iter().find(|s| s.def.name == name) {
        Some(s) if key_json(s) == *k => Ok(()),
        Some(_) => Err(format!("{name}: not bitspkg's definition of this key")),
        None => Err(format!("{name}: not a key bitspkg defines")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn register(keys: Vec<Json>) -> Json {
        Json::obj().with("op", "register").with("owner", OWNER).with("keys", Json::Arr(keys))
    }

    fn unregister(prefix: &str) -> Json {
        Json::obj().with("op", "unregister").with("owner", OWNER).with("prefix", prefix).with("forget", true)
    }

    fn pkg_keys(names: &[&str]) -> Vec<Json> {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        sources::keys(&names).iter().map(key_json).collect()
    }

    fn app(key: &str) -> Json {
        Json::obj().with("key", key)
    }

    /// proves: a request bitspkg never sends is refused before settingsd is asked (the socket does not exist, so a
    /// request that got through would fail with "not reachable"), for root as well: reads, other owners, lines that
    /// are no JSON, the removal of every key under the owner name (which releases the name in settingsd) or of a
    /// `pkg.*` key, keys outside `pkg.*` and `app.<package>.`, and `pkg.*` keys defined otherwise than bitspkg does.
    #[test]
    fn only_bitspkgs_registrations_pass() {
        let gone = Path::new("/nonexistent/settings.sock");
        let mut cpu = pkg_keys(&[]).into_iter().find(|k| k.str("key") == Some("pkg.cpu_level")).unwrap();
        if let Json::Obj(fields) = &mut cpu {
            fields.retain(|(f, _)| f != "default");
            fields.push(("default".into(), Json::Str("znver4".into())));
        }
        let refused = [
            r#"{"op":"get","key":"pkg.cpu_level"}"#.to_string(),
            r#"{"op":"set","owner":"bitspkg","key":"app.x.y","value":"1"}"#.into(),
            r#"{"op":"register","owner":"permd","keys":[]}"#.into(),
            r#"{"op":"unregister","owner":"settingsd","prefix":"app."}"#.into(),
            "register bitspkg".into(),
            unregister("").to_text(),
            unregister("app").to_text(),
            unregister("app.").to_text(),
            unregister("pkg").to_text(),
            unregister("pkg.").to_text(),
            unregister("pkg.sources.order").to_text(),
            unregister("app.Bad.").to_text(),
            Json::obj().with("op", "unregister").with("owner", OWNER).with("prefix", "app.x.").with("forget", "yes").to_text(),
            register(vec![]).to_text(),
            register(vec![app("other.ns.key")]).to_text(),
            register(vec![app("pkg.made.up")]).to_text(),
            register(vec![cpu]).to_text(),
            register(vec![app("pkg.sources.a.b.servers")]).to_text(),
            register(vec![app("app.Bad.y")]).to_text(),
            register(vec![app("app.x.y"), app("app.z.w")]).to_text(),
        ];
        for l in &refused {
            let mut out = Vec::new();
            let e = run(gone, l.as_bytes(), &mut out).expect_err(l);
            assert!(!e.contains("not reachable"), "{l}: {e}");
            assert!(out.is_empty(), "{l}");
            if let Ok(j) = json::parse(l) {
                assert!(vet(&j, true).is_err(), "root too: {l}");
            }
        }
        let pkg = register(pkg_keys(&["core", "cachyos-v3"])).to_text();
        let e = run(gone, pkg.as_bytes(), Vec::new()).expect_err("no settingsd");
        assert!(e.contains("not reachable"), "{e}");
    }

    /// proves: a package's keys pass only for root (installs, removals, init's register): a program of uid 1000
    /// cannot register `app.x.y` and then forget it, which would release the owner name while no `pkg.*` key is
    /// registered yet (early boot); `pkg.*` keys (`bitspkg search`) pass for every user, and only the checked
    /// parts of a request reach settingsd.
    #[test]
    fn a_packages_keys_pass_for_root_only() {
        for j in [register(vec![app("app.x.y"), app("app.x.z.w")]), unregister("app.x."), unregister("app.x.y")] {
            assert!(vet(&j, false).unwrap_err().contains("root's"), "{}", j.to_text());
            assert_eq!(vet(&j, true).unwrap(), j, "root");
        }
        let pkg = register(pkg_keys(&["core"]));
        assert_eq!(vet(&pkg, false).unwrap(), pkg);
        let mut extra = unregister("app.x.");
        if let Json::Obj(f) = &mut extra {
            f.push(("owner_also".into(), Json::Str("permd".into())));
        }
        assert_eq!(vet(&extra, true).unwrap(), unregister("app.x."));
    }
}

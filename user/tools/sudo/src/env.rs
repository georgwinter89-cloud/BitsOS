//! The command's environment and path as sudoers' defaults give them (env_reset, env_keep, env_check, ignore_dot;
//! sudoers(5) and plugins/sudoers/env.c of sudo 1.9.17p2).

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use crate::users::User;

/// env.c `initial_keepenv_table`: kept as they are.
const KEEP: [&str; 11] = ["COLORS", "DISPLAY", "HOSTNAME", "KRB5CCNAME", "LS_COLORS", "PATH", "PS1", "PS2", "XAUTHORITY", "XAUTHORIZATION", "XDG_CURRENT_DESKTOP"];
/// env.c `initial_checkenv_table`: kept unless the value holds '/' or '%' (TZ: `tz_is_safe`). `LC_*` is a pattern.
const CHECK: [&str; 6] = ["COLORTERM", "LANG", "LANGUAGE", "LINGUAS", "TERM", "TZ"];
/// _PATH_ZONEINFO on Arch.
const ZONEINFO: &str = "/usr/share/zoneinfo";

/// env.c `tz_is_safe`: an optional ':', a path only below the zone files, printable characters without spaces, no
/// ".." element, shorter than PATH_MAX.
pub fn tz_is_safe(v: &str) -> bool {
    let t = v.strip_prefix(':').unwrap_or(v);
    if t.starts_with('/') && !t.strip_prefix(ZONEINFO).is_some_and(|r| r.starts_with('/')) {
        return false;
    }
    t.len() < 4096 && t.bytes().all(|b| b.is_ascii_graphic()) && !t.split('/').any(|e| e == "..")
}

fn kept(k: &str, v: &OsString) -> bool {
    if KEEP.contains(&k) {
        return true;
    }
    if !(CHECK.contains(&k) || k.starts_with("LC_")) {
        return false;
    }
    match v.to_str() {
        Some(v) if k == "TZ" => tz_is_safe(v),
        Some(v) => !v.contains(['/', '%']),
        None => false,
    }
}

/// The environment env_reset gives: what env_keep and env_check let through from `vars`, the target's HOME, SHELL,
/// USER, LOGNAME and MAIL, and the SUDO_* variables.
pub fn environment(vars: impl Iterator<Item = (OsString, OsString)>, user: &User, target: &User, cmd: &str) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = vars.filter(|(k, v)| k.to_str().is_some_and(|k| kept(k, v))).collect();
    for (k, v) in [
        ("HOME", target.home.clone()),
        ("SHELL", target.shell.clone()),
        ("USER", target.name.clone()),
        ("LOGNAME", target.name.clone()),
        ("MAIL", format!("/var/mail/{}", target.name)),
        ("SUDO_USER", user.name.clone()),
        ("SUDO_UID", user.uid.to_string()),
        ("SUDO_GID", user.gid.to_string()),
        ("SUDO_HOME", user.home.clone()),
        ("SUDO_COMMAND", cmd.to_string()),
    ] {
        env.retain(|(x, _)| x != k);
        env.push((k.into(), v.into()));
    }
    env
}

/// The command as sudo finds it: a name with a '/' as it is, else the first executable `dir/name` of `path`.
/// ignore_dot (on by default): "." and empty entries, which mean the current folder, are skipped.
pub fn find_in_path(cmd: &OsString, path: Option<&OsString>, exe: impl Fn(&std::path::Path) -> bool) -> Option<PathBuf> {
    if cmd.as_bytes().contains(&b'/') {
        return Some(cmd.into());
    }
    std::env::split_paths(path?).filter(|d| !d.as_os_str().is_empty() && d.as_os_str() != ".").map(|d| d.join(cmd)).find(|p| exe(p))
}

/// A shell's `-c` text from the command's words: each word with its special characters escaped (sudo's rule).
pub fn shell_text(cmd: &[OsString]) -> String {
    cmd.iter()
        .map(|w| {
            w.to_string_lossy().chars().fold(String::new(), |mut s, c| {
                if !(c.is_alphanumeric() || "_-$/.,:=+@%".contains(c)) {
                    s.push('\\');
                }
                s.push(c);
                s
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The shell `-s` runs: $SHELL, else the invoking user's passwd entry (sudo(8)).
pub fn shell_for_s(shell_var: Option<OsString>, user: &User) -> OsString {
    shell_var.filter(|s| !s.is_empty()).unwrap_or_else(|| user.shell.clone().into())
}

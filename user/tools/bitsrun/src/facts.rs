//! The facts a plan is made from, read from the file system: the tree, the system's files and folders, the user.

use crate::plan::{DEVICES, Kind, SYSTEM_ETC, SYSTEM_FONTS, System, Tree, USER_FOLDERS};
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

pub struct FsTree(pub PathBuf);

impl FsTree {
    fn at(&self, rel: &str) -> PathBuf {
        if rel.is_empty() { self.0.clone() } else { self.0.join(rel) }
    }
}

impl Tree for FsTree {
    fn kind(&self, rel: &str) -> Kind {
        match fs::symlink_metadata(self.at(rel)) {
            Err(e) if e.kind() == ErrorKind::NotFound => Kind::Missing,
            // Not to be looked at is not to be shown either; said once per name.
            Err(e) => {
                io_event("pkg.run.tree.unreadable", &self.at(rel), &e);
                Kind::Missing
            }
            Ok(m) if m.file_type().is_symlink() => Kind::Link,
            Ok(m) if m.is_dir() => Kind::Dir,
            Ok(m) if m.is_file() => Kind::File,
            Ok(_) => Kind::Other,
        }
    }
    fn list(&self, rel: &str) -> Vec<String> {
        let dir = self.at(rel);
        let mut v: Vec<String> = Vec::new();
        match fs::read_dir(&dir) {
            Ok(rd) => {
                for e in rd {
                    match e.map(|e| e.file_name().into_string()) {
                        Ok(Ok(n)) => v.push(n),
                        // A view is built from text: a name that is no UTF-8 cannot be in it.
                        Ok(Err(n)) => crate::event("pkg.run.tree.name_skipped", &[("dir", &dir.to_string_lossy()), ("name", &n.to_string_lossy())]),
                        Err(e) => io_event("pkg.run.tree.unreadable", &dir, &e),
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => io_event("pkg.run.tree.unreadable", &dir, &e),
        }
        v.sort();
        v
    }
    fn link(&self, rel: &str) -> Option<String> {
        fs::read_link(self.at(rel)).ok().and_then(|t| t.into_os_string().into_string().ok())
    }
}

/// What the system offers the view; `etc` is the system's /etc (the image's), `home` the user's home folder.
pub fn system(etc: &Path, uid: u32, home: &str) -> System {
    let file = |p: &Path| match fs::metadata(p) {
        Ok(m) => m.is_file(),
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => {
            io_event("pkg.run.etc.unreadable", p, &e);
            false
        }
    };
    let dir = |p: &str| Path::new(p).is_dir();
    let runtime = format!("/run/user/{uid}");
    System {
        etc: SYSTEM_ETC
            .iter()
            .filter(|n| file(&etc.join(n)))
            .map(|n| (n.to_string(), etc.join(n).to_string_lossy().into_owned()))
            .collect(),
        runtime_dir: dir(&runtime).then(|| runtime.clone()),
        x11: dir("/tmp/.X11-unix").then(|| "/tmp/.X11-unix".to_string()),
        sys: dir("/sys"),
        devices: DEVICES.iter().filter(|(_, d)| dir(d)).map(|(c, d)| (c.to_string(), d.to_string())).collect(),
        user_folders: USER_FOLDERS.iter().filter(|f| dir(&format!("{home}/{f}"))).map(|f| f.to_string()).collect(),
        fonts: dir(SYSTEM_FONTS).then(|| SYSTEM_FONTS.to_string()),
        prog_sockets: prog_sockets(Path::new(&runtime)),
    }
}

/// Every program-window socket (`*.prog`, FX's) in the runtime folder now, whatever WAYLAND_DISPLAY says: a
/// program could name any of them itself. A folder or entry that cannot be read is said.
fn prog_sockets(runtime: &Path) -> Vec<String> {
    use std::os::unix::fs::FileTypeExt;
    let rd = match fs::read_dir(runtime) {
        Ok(rd) => rd,
        Err(e) if e.kind() == ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            io_event("pkg.run.socket.unreadable", runtime, &e);
            return Vec::new();
        }
    };
    let mut v = Vec::new();
    for e in rd {
        let e = match e {
            Ok(e) => e,
            Err(x) => {
                io_event("pkg.run.socket.unreadable", runtime, &x);
                continue;
            }
        };
        if !e.file_name().to_string_lossy().ends_with(".prog") {
            continue;
        }
        match e.file_type() {
            Ok(t) if t.is_socket() => v.push(e.path().to_string_lossy().into_owned()),
            Ok(_) => {}
            Err(x) => io_event("pkg.run.socket.unreadable", &e.path(), &x),
        }
    }
    v.sort();
    v
}

/// `X-BitsOS-Window` of the first of `desktops` (files of the installed version) that names one; a file that
/// cannot be read or parsed is said and names none.
pub fn window(desktops: &[PathBuf]) -> Option<String> {
    desktops.iter().find_map(|p| {
        let parsed = fs::File::open(p)
            .and_then(|f| {
                let mut b = Vec::new();
                f.take(desktopentry::MAX_BYTES as u64 + 1).read_to_end(&mut b).map(|_| b)
            })
            .map_err(|e| e.to_string())
            .and_then(|b| desktopentry::parse(&b, &p.to_string_lossy()).map_err(|e| e.to_string()));
        match parsed {
            Ok(d) => (!d.window.is_empty()).then(|| d.window.clone()),
            Err(e) => {
                crate::event("pkg.run.desktop_unreadable", &[("path", &p.to_string_lossy()), ("reason", &e)]);
                None
            }
        }
    })
}

/// (name, home) of `uid` in a passwd file (read up to 1 MiB; a hostile line is skipped).
pub fn passwd(path: &Path, uid: u32) -> Option<(String, String)> {
    let mut t = String::new();
    if let Err(e) = fs::File::open(path).and_then(|f| f.take(1 << 20).read_to_string(&mut t)) {
        // No passwd file (a bare system) names nobody; another error is said, and the home comes from HOME.
        if e.kind() != ErrorKind::NotFound {
            io_event("pkg.run.passwd.unreadable", path, &e);
        }
        return None;
    }
    t.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() >= 7 && f[2].parse::<u32>().ok() == Some(uid) && f[5].starts_with('/')).then(|| (f[0].to_string(), f[5].to_string()))
    })
}

/// The caller as a view needs it: (home folder, as [`home`] picks it; name, passwd's or `u<uid>`).
pub fn person(uid: u32) -> (String, String) {
    let pw = passwd(Path::new("/etc/passwd"), uid);
    let home = home(std::env::var("HOME").ok().as_deref(), pw.as_ref(), uid);
    let user = pw.map(|(n, _)| n).unwrap_or_else(|| format!("u{uid}"));
    (home, user)
}

/// The caller's environment as text, and the names of the entries that are no UTF-8: a view is built from text,
/// so those are left out, and the caller says so.
pub fn environment() -> (Vec<(String, String)>, Vec<String>) {
    let mut skipped = Vec::new();
    let env = std::env::vars_os()
        .filter_map(|(k, v)| match (k.into_string(), v.into_string()) {
            (Ok(k), Ok(v)) => Some((k, v)),
            (k, _) => {
                skipped.push(k.unwrap_or_else(|k| k.to_string_lossy().into_owned()));
                None
            }
        })
        .collect();
    (env, skipped)
}

/// A failed look at `path` as one event line (B6).
fn io_event(name: &str, path: &Path, e: &std::io::Error) {
    crate::event(name, &[("path", &path.to_string_lossy()), ("error", &e.to_string())]);
}

/// The home folder: `$HOME` when it is an absolute folder other than `/`, else the passwd entry's, else
/// `/data/home/<uid>` (init's PASSWD for user 1000).
pub fn home(env_home: Option<&str>, pw: Option<&(String, String)>, uid: u32) -> String {
    match env_home {
        Some(h) if h.starts_with('/') && h != "/" && Path::new(h).is_dir() && !h.contains("/../") => h.trim_end_matches('/').to_string(),
        _ => pw.map(|(_, h)| h.clone()).unwrap_or_else(|| format!("/data/home/{uid}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `*.prog` socket of the runtime folder is found, also one WAYLAND_DISPLAY does not name; a plain file
    /// of that name and another socket are not.
    #[test]
    fn every_program_window_socket_is_found() {
        let d = std::env::temp_dir().join(format!("bitsrun-prog-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let _a = std::os::unix::net::UnixListener::bind(d.join("wayland-0.prog")).unwrap();
        let _b = std::os::unix::net::UnixListener::bind(d.join("wayland-7.prog")).unwrap();
        let _c = std::os::unix::net::UnixListener::bind(d.join("wayland-0")).unwrap();
        fs::write(d.join("x.prog"), "").unwrap();
        let s = |n: &str| d.join(n).to_string_lossy().into_owned();
        assert_eq!(prog_sockets(&d), [s("wayland-0.prog"), s("wayland-7.prog")]);
        assert!(prog_sockets(&d.join("nosuch")).is_empty());
        fs::remove_dir_all(&d).unwrap();
    }
}

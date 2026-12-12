//! A mirror without a network for the repository tests: sync databases and pacman's `.files` built as repo-add
//! writes them (gzip tars, one `<name>-<version>/desc` and `files` per package), and a stand-in for /bin/fetch.

use super::repodata::{files_entries, tar};
use bitspkg::repo::download::Fetcher;
use bitspkg::repo::unpack;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// The sha256 every package of `db` names.
pub const SHA: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

/// A gzip tar of (path, content) files.
pub fn tar_gz(entries: &[(String, String)]) -> Vec<u8> {
    let t = tar(entries);
    let mut v = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
    v.extend(miniz_oxide::deflate::compress_to_vec(&t, 1));
    v.extend(unpack::crc32(&t).to_le_bytes());
    v.extend((t.len() as u32).to_le_bytes());
    v
}

/// A gzip database of `pkgs` (name, version, builddate, makedepends), every package with sha256 `SHA`.
pub fn db(pkgs: &[(&str, &str, i64, &str)]) -> Vec<u8> {
    let e: Vec<(String, String)> = pkgs
        .iter()
        .map(|(n, v, date, make)| {
            let d = format!(
                "%FILENAME%\n{n}-{v}-x86_64.pkg.tar.zst\n\n%NAME%\n{n}\n\n%VERSION%\n{v}\n\n%DESC%\n{n} does things\n\n%ARCH%\nx86_64\n\n%CSIZE%\n10\n\n%ISIZE%\n20\n\n%SHA256SUM%\n{SHA}\n\n%BUILDDATE%\n{date}\n\n%MAKEDEPENDS%\n{make}\n\n"
            );
            (format!("{n}-{v}/desc"), d)
        })
        .collect();
    tar_gz(&e)
}

/// pacman's `.files` for packages (name, version, sha256, paths), gzip as repo-add writes it.
pub fn files_db(pkgs: &[(&str, &str, &str, &[&str])]) -> Vec<u8> {
    tar_gz(&files_entries(pkgs))
}

pub fn put(p: &Path, b: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, b).unwrap();
}

/// `<dir>/<repo>.db` and its `.files` (each package's list: `usr/bin/<name>`), as repo-add publishes them.
pub fn put_db(dir: &Path, repo: &str, pkgs: &[(&str, &str, i64, &str)]) {
    put(&dir.join(format!("{repo}.db")), &db(pkgs));
    let lists: Vec<(&str, &str, &str, Vec<String>)> = pkgs.iter().map(|(n, v, _, _)| (*n, *v, SHA, vec![format!("usr/bin/{n}")])).collect();
    let refs: Vec<Vec<&str>> = lists.iter().map(|l| l.3.iter().map(String::as_str).collect()).collect();
    let rows: Vec<(&str, &str, &str, &[&str])> = lists.iter().zip(&refs).map(|(l, r)| (l.0, l.1, l.2, r.as_slice())).collect();
    put(&dir.join(format!("{repo}.files")), &files_db(&rows));
}

/// A stand-in for fetch: `http://fix/<path>` is `<mirrors>/<path>`; a missing file is HTTP 404, a file with a
/// `<file>.403` beside it is HTTP 403 Forbidden (fetch's exit 7 and stderr line). Every URL asked for is a line
/// of `<d>/fetch.log`.
pub fn fake_fetch(d: &Path, mirrors: &Path) -> Fetcher {
    let exe = d.join("fetch");
    let script = format!(
        "#!/bin/bash\nout=\"\"; url=\"\"\nwhile [ $# -gt 0 ]; do case \"$1\" in -o) out=\"$2\"; shift 2;; --) url=\"$2\"; shift 2;; -q) shift;; *) shift 2;; esac; done\necho \"$url\" >> \"{}\"\nsrc=\"{}/${{url#http://fix/}}\"\nif [ -f \"$src.403\" ]; then echo \"fetch: HTTP 403 Forbidden\" >&2; exit 7; fi\nif [ -f \"$src\" ]; then cp \"$src\" \"$out\"; else echo \"fetch: HTTP 404 Not Found\" >&2; exit 7; fi\n",
        d.join("fetch.log").display(),
        mirrors.display()
    );
    std::fs::write(&exe, script).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    Fetcher { exe, drop_to: None, timeout: 5, max_time: 20 }
}

/// The URLs the stand-in was asked for so far.
pub fn asked(d: &Path) -> Vec<String> {
    std::fs::read_to_string(d.join("fetch.log")).unwrap_or_default().lines().map(str::to_string).collect()
}

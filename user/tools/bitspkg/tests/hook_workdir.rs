//! RV-6 on the host, as the normal user (the hooks' uid and the installer's are one here): the hooks' work folder
//! `.trig` while a hook runs and after it. A stand-in for bitsrun (BITSPKG_BITSRUN) gets the run's output folder
//! as its stdin, as the real one does; it notes the work folder's mode, plants a link to a folder outside in its
//! output folder, writes ld.so.cache and ends with 0 or 1. Checked: `.trig` is 0700 while the hook runs, it is gone
//! from the version after a run that worked and after one that failed, the folder the link pointed to is
//! untouched, and only the output the emulation names reaches the tree.

mod common;

use bitspkg::manifest::{FileEntry, Origin};
use bitspkg::repo::pkgs::{Linker, List};
use bitspkg::repo::tree::{self, Names, Part};
use bitspkg::repo::trigger::Outcome;
use bitspkg::store::Store;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const HOOK: &str = "[Trigger]\nType = Path\nOperation = Install\nTarget = usr/lib/*\n[Action]\nWhen = PostTransaction\nExec = /usr/bin/ldconfig\n";

fn stand_in(at: &Path, log: &Path, outside: &Path, code: i32) {
    let script = format!(
        "#!/bin/sh\nd=$(readlink /proc/self/fd/0)\nstat -c %a \"$(dirname \"$d\")\" > '{}'\nln -s '{}' /proc/self/fd/0/evil\nprintf cache > /proc/self/fd/0/ld.so.cache\nexit {code}\n",
        log.display(),
        outside.display()
    );
    std::fs::write(at, script).unwrap();
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn part(lk: &mut Linker) -> Part {
    let mut files = Vec::new();
    for (path, body, exec) in [("usr/share/libalpm/hooks/11-glibc-ldconfig.hook", HOOK, false), ("usr/bin/ldconfig", "#!/bin/sh\n", true), ("usr/lib/libx.so", "x", false)] {
        let mut b = body.as_bytes();
        let mut read = |buf: &mut [u8]| std::io::Read::read(&mut b, buf).map_err(|e| e.to_string());
        let fe: FileEntry = lk.store(&mut read, path, exec).unwrap();
        files.push(FileEntry { path: path.to_string(), ..fe });
    }
    let dirs = ["usr", "usr/bin", "usr/lib", "usr/share", "usr/share/libalpm", "usr/share/libalpm/hooks"].map(String::from).to_vec();
    let origin = Origin { repo: "core".into(), name: "glibc".into(), version: "1-1".into(), filename: "glibc-1-1.pkg.tar.zst".into(), sha256: "ab".repeat(32), packager: "Probe <probe@example.org>".into(), key: "AB".repeat(20) };
    Part { pkg: "glibc".into(), folder: "1-1".into(), list: List { files, dirs, ..List::default() }, origin }
}

/// The hooks' work folder .trig is mode 0700 while a hook runs and is gone after a good and a failed run, without following a planted link.
#[test]
fn the_hooks_work_folder_is_roots_alone_and_goes_after_every_run() {
    let d = common::tmp("hook-workdir");
    let st = Store::new(&d.join("store"));
    st.ensure_layout().unwrap();
    let outside = d.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep"), b"keep").unwrap();
    let (bitsrun, log) = (d.join("bitsrun"), d.join("mode"));
    // SAFETY: this binary's only test; Runner::new reads the variable on this thread.
    unsafe { std::env::set_var("BITSPKG_BITSRUN", &bitsrun) };
    for (code, version) in [(0, "1-1"), (1, "1-2")] {
        stand_in(&bitsrun, &log, &outside, code);
        let _ = std::fs::remove_file(&log);
        let mut lk = Linker::new(&st);
        let parts = [part(&mut lk)];
        let n = Names { prog: "probe", version, with: &[], de: "Probe", en: "Probe" };
        let built = tree::build(&st, &mut lk, &n, &parts).unwrap_or_else(|e| panic!("{code}: {e:?}"));
        let hook = built.triggers.iter().find(|r| r.hook == "11-glibc-ldconfig").unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap().trim(), "700", "{code}: .trig while the hook runs");
        let v = st.version_dir("probe", version);
        assert!(!v.join(".trig").exists() && v.join("root").is_dir(), "{code}: .trig is gone from the version");
        assert!(!st.pkg("probe").join(format!(".new-{version}")).exists(), "{code}: no staging left");
        assert_eq!(std::fs::read(outside.join("keep")).unwrap(), b"keep", "{code}: the link's target is untouched");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1, "{code}: nothing was put into the folder outside");
        assert!(std::fs::symlink_metadata(v.join("root/evil")).is_err() && std::fs::symlink_metadata(v.join("root/etc/evil")).is_err());
        match (code, &hook.outcome) {
            (0, Outcome::Emulated(_)) => assert_eq!(std::fs::read(v.join("root/etc/ld.so.cache")).unwrap(), b"cache"),
            (1, Outcome::Failed(e)) => assert!(e.contains("endete mit 1") && !v.join("root/etc/ld.so.cache").exists(), "{e}"),
            (c, o) => panic!("{c}: {o:?}"),
        }
    }
}

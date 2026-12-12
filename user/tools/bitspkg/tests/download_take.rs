//! Audit B4: what root takes from the download user's folder is read through the descriptor it opened and copied
//! into root's own file while it is hashed; the name in that folder no longer counts once the file is taken. Run
//! as the normal user here: the download user and root are the same uid, the folder and descriptor rules are not.

mod common;

use bitspkg::repo::download::{Fetcher, Got};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn taken(f: &Fetcher, wd: &bitspkg::repo::download::WorkDir, max: u64) -> bitspkg::repo::download::Taken {
    match f.get(wd, "http://fix/a/x.pkg", "x.pkg", max) {
        Got::File(t) => t,
        other => panic!("{other:?}"),
    }
}

/// A stand-in for fetch that leaves `what` (a shell line on `$out`) in place of the file.
fn planting(d: &Path, what: &str) -> Fetcher {
    let exe = d.join(format!("fetch-{}", what.len()));
    let script = format!("#!/bin/bash\nout=\"\"\nwhile [ $# -gt 0 ]; do case \"$1\" in -o) out=\"$2\"; shift 2;; --) shift 2;; -q) shift;; *) shift 2;; esac; done\n{what}\n");
    std::fs::write(&exe, script).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    Fetcher { exe, drop_to: None, timeout: 5, max_time: 20 }
}

/// A file the download user swaps after the take-over is not what root keeps, one it keeps writing past the
/// limit is refused and leaves no copy, and a link or a FIFO in place of the file is refused at once.
#[test]
fn a_download_is_copied_through_the_descriptor_root_opened() {
    let d = common::tmp("take");
    let mirrors = d.join("m");
    common::mirror::put(&mirrors.join("a/x.pkg"), b"the real bytes");
    let f = common::mirror::fake_fetch(&d, &mirrors);
    let wd = f.workdir(&d).unwrap();
    let t = taken(&f, &wd, 100);
    std::fs::write(wd.path.join("swap"), b"other bytes, longer").unwrap();
    std::fs::rename(wd.path.join("swap"), wd.path.join("x.pkg")).unwrap();
    let (h, n) = t.copy_to(&d.join("mine"), 0o644).unwrap();
    assert_eq!(std::fs::read(d.join("mine")).unwrap(), b"the real bytes");
    assert_eq!((h, n), bitspkg::fsx::hash_file(&mirrors.join("a/x.pkg")).unwrap());
    assert!(!wd.path.join("x.pkg").exists(), "the name in the download folder goes with the take");

    let t = taken(&f, &wd, 20);
    let mut w = std::fs::OpenOptions::new().append(true).open(wd.path.join("x.pkg")).unwrap();
    std::io::Write::write_all(&mut w, b" and ten more").unwrap();
    let e = t.copy_to(&d.join("mine2"), 0o644).unwrap_err();
    assert!(e.contains("größer als 20 Bytes"), "{e}");
    assert!(!d.join("mine2").exists(), "a refused copy goes");
    let t = taken(&f, &wd, 20);
    std::io::Write::write_all(&mut std::fs::OpenOptions::new().append(true).open(wd.path.join("x.pkg")).unwrap(), b" and ten more").unwrap();
    assert!(t.read_all().unwrap_err().contains("größer als 20 Bytes"));

    let start = std::time::Instant::now();
    for plant in [format!("ln -s {} \"$out\"", mirrors.join("a/x.pkg").display()), String::from("mkfifo \"$out\""), String::from("mkdir \"$out\"")] {
        match planting(&d, &plant).get(&wd, "http://fix/a/x.pkg", "x.pkg", 100) {
            Got::Failed(e) => assert!(e.contains("x.pkg"), "{plant}: {e}"),
            other => panic!("{plant}: {other:?}"),
        }
        std::process::Command::new("rm").arg("-rf").arg(wd.path.join("x.pkg")).status().unwrap();
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(10), "a FIFO never blocks the take-over");
}

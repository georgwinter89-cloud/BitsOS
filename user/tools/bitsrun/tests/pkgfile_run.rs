//! PK-F: a program installed from a package file starts on bitsrun's way like any installed program, and the
//! window its `.desktop` names (`X-BitsOS-Window`) is what bitsrun reads for the program-window socket.

#[path = "../../bitspkg/tests/common/pkgfile.rs"]
mod pkgfile;

use bitspkg::repo::apply::{self, Target};
use bitspkg::repo::download::Fetcher;
use bitspkg::repo::localpkg;
use bitspkg::repo::sources::{Config, Level};
use bitspkg::store::Store;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bitsrun-pkgfile-{tag}-{}", std::process::id()));
    let _ = Command::new("chmod").arg("-R").arg("u+w").arg(&d).status();
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// `name` 1.0-1 from a package file into the store at `root` (its .desktop with `extra` lines).
fn install(d: &Path, root: &Path, name: &str, extra: &str) {
    let f = d.join(format!("{name}-1.0-1-x86_64.pkg.tar.zst"));
    std::fs::write(&f, pkgfile::program(name, "1.0-1", extra, "")).unwrap();
    let facts = localpkg::inspect(&f, f.file_name().unwrap().to_str().unwrap(), 1 << 30).unwrap();
    let cfg = Config { level: Level::V3, sources: Vec::new(), origin: "test".into(), space_max_gb: None, updates: Default::default() };
    let fetch = Fetcher { exe: "/nonexistent/fetch".into(), drop_to: None, timeout: 1, max_time: 1 };
    let rep = apply::install_target(&Store::new(root), &cfg, Target::File(&f, &facts), &[], &fetch);
    assert!(rep.refused.is_none(), "{}", rep.text());
}

/// bitsrun plans the file's program in its view (its command from the tree's /usr/bin), and reads the window of
/// a program whose `.desktop` names one; a program without the key has none.
#[test]
fn a_file_program_starts_on_bitsruns_way() {
    let d = tmp("run");
    let root = d.join("store");
    install(&d, &root, "pfwin", "X-BitsOS-Window=pfwin\n");
    install(&d, &root, "pfplain", "");
    let o = Command::new(env!("CARGO_BIN_EXE_bitsrun")).args(["--store", root.to_str().unwrap(), "--plan", "pfwin", "x"]).output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    if usys::geteuid() == Ok(0) {
        // As root bitsrun starts no program (cli.rs says the same); the rest needs a user.
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success() && err.contains("keine Programme als root"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
        return;
    }
    assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr));
    let usr = format!("ro-bind {}/apps/pfwin/1.0-1+1/root/usr -> /usr", root.canonicalize().unwrap().display());
    assert!(out.contains(&usr) && out.contains("run /usr/bin/pfwin x"), "{out}");
    let st = Store::new(&root);
    let desktops = |n: &str| {
        let v = st.current(n).unwrap();
        st.manifest(n, &v).unwrap().launch.iter().map(|l| st.version_dir(n, &v).join(&l.desktop)).collect::<Vec<_>>()
    };
    assert_eq!(bitsrun::facts::window(&desktops("pfwin")).as_deref(), Some("pfwin"));
    assert_eq!(bitsrun::facts::window(&desktops("pfplain")), None);
    let _ = Command::new("chmod").arg("-R").arg("u+w").arg(&d).status();
    let _ = std::fs::remove_dir_all(&d);
}

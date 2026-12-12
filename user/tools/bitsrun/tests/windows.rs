//! Wave 53: `bitsrun --windows FILE` on the host with a fake `wine` launcher in PATH that writes down its argv: a
//! program and an installer reach the launcher as their command, refusals start nothing and say why on the line
//! the desktop's card shows ("» ").

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bitsrun-windows-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// A `wine` in `d/bin` that writes its arguments, one per line, to `d/argv`.
fn fake_wine(d: &Path) -> PathBuf {
    let bin = d.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let w = bin.join("wine");
    fs::write(&w, format!("#!/bin/sh\nfor a in \"$@\"; do echo \"$a\"; done > {}\n", d.join("argv").display())).unwrap();
    fs::set_permissions(&w, fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

fn run(args: &[&str], path: &Path) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_bitsrun")).args(args).env("PATH", path).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into(), String::from_utf8_lossy(&o.stderr).into())
}

#[test]
fn exe_and_msi_reach_the_wine_launcher() {
    let d = tmp("start");
    let bin = fake_wine(&d);
    let (exe, msi) = (d.join("Setup Tool.EXE"), d.join("office.msi"));
    fs::write(&exe, "MZ").unwrap();
    fs::write(&msi, "msi").unwrap();
    let (e, m) = (exe.to_str().unwrap(), msi.to_str().unwrap());
    if usys::geteuid() == Ok(0) {
        let (code, _, err) = run(&["--windows", e], &bin);
        assert!(code == 1 && err.contains("keine Programme als root") && !d.join("argv").exists(), "{err}");
        fs::remove_dir_all(&d).unwrap();
        return;
    }
    let (code, _, err) = run(&["--windows", e, "/S", "a b"], &bin);
    assert_eq!(code, 0, "{err}");
    assert_eq!(fs::read_to_string(d.join("argv")).unwrap(), format!("{e}\n/S\na b\n"));
    let (code, _, err) = run(&["--windows", m], &bin);
    assert_eq!(code, 0, "{err}");
    assert_eq!(fs::read_to_string(d.join("argv")).unwrap(), format!("msiexec\n/i\n{m}\n"));
    fs::remove_file(d.join("argv")).unwrap();
    let (code, out, err) = run(&["--plan", "--windows", m], &bin);
    assert_eq!((code, out.trim()), (0, format!("run wine msiexec /i {m}").as_str()), "{err}");
    assert!(!d.join("argv").exists(), "--plan starts nothing");
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn what_is_no_windows_file_starts_nothing_and_says_why() {
    let d = tmp("refused");
    let bin = fake_wine(&d);
    let txt = d.join("readme.txt");
    fs::write(&txt, "x").unwrap();
    let missing = d.join("fehlt.exe");
    let folder = d.join("ordner.exe");
    fs::create_dir_all(&folder).unwrap();
    for (args, why) in [
        (vec!["--windows", txt.to_str().unwrap()], "kein Windows-Programm"),
        (vec!["--windows", "setup.exe"], "ganzen Pfad"),
        (vec!["--windows", missing.to_str().unwrap()], "gibt es nicht"),
        (vec!["--windows", folder.to_str().unwrap()], "keine Datei"),
        (vec!["--store", "/x", "--windows", missing.to_str().unwrap()], "nur --plan"),
    ] {
        let (code, _, err) = run(&args, &bin);
        let root = usys::geteuid() == Ok(0);
        assert!(code == 1 && (err.contains("» ") && (err.contains(why) || root)), "{args:?}: {code} {err}");
        assert!(!d.join("argv").exists(), "{args:?} started wine");
    }
    let (code, _, err) = run(&["--windows"], &bin);
    assert!(code == 2 && err.contains("usage"), "--windows without a file: {err}");
    fs::remove_dir_all(&d).unwrap();
}

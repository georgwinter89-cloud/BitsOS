//! FP-1: which `.desktop` files give a program a window (the stick's and installed packages'), who the judge lets
//! in by the kernel's record of a program (the label as BitsOS's kernel writes it, crates/proc peer.rs), and how a
//! window's service starts: once, as uid 1000 only, through bitsrun for a package, ending with bitscomp.

use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::library::tests::{desktop, exe, scratch, script, write};
use crate::library::{Index, Roots, scan};
use crate::pwin::judge::{Allowed, Judged, judge};

/// A stand-in program file: not a script (the kernel names a script's interpreter, which the windows refuse).
fn program(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, b"\x7fELF\x02\x01\x01\0stand-in").unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A package `name` (generation 1) with `desktop` as its entry, its program file `usr/bin/<prog>` and its id.
fn package(apps: &Path, name: &str, prog: &str, entry: &str, id: Option<&str>) -> PathBuf {
    let root = apps.join(name).join("1/root");
    program(&root.join("usr/bin").join(prog));
    write(&root.join("usr/share/applications").join(format!("{name}.desktop")), entry);
    std::os::unix::fs::symlink("1", apps.join(name).join("current")).unwrap();
    if let Some(id) = id {
        write(&apps.join(name).join("id"), id);
    }
    root.join("usr/bin").join(prog)
}

/// A stick and an /apps with every case: the stick's test program with a service, a relative TryExec, bitscomp's
/// own id, a service without a window, a script, a program outside the stick's folder; a package with a window and
/// a service, one whose window is not its name, one without its id, one whose program is a script.
fn roots(root: &Path) -> Roots {
    let (bin, apps) = (root.join("bin"), root.join("apps"));
    program(&bin.join("progwin-demo"));
    script(&bin.join("schreiber"));
    let demo = bin.join("progwin-demo");
    write(&bin.join("progwin-demo.desktop"), &desktop("Probe", "progwin-demo", &format!("TryExec={}\nX-BitsOS-Window=progwin-demo\nX-BitsOS-Serve=serve --leise\n", demo.display())));
    write(&bin.join("schreiber.desktop"), &desktop("Schreiber", "schreiber", "TryExec=schreiber\nX-BitsOS-Window=schreiber\n"));
    write(&bin.join("bitscomp.fremd.desktop"), &desktop("Fremd", "schreiber", &format!("TryExec={}\nX-BitsOS-Window=fremd\n", demo.display())));
    write(&bin.join("dienst.desktop"), &desktop("Dienst", "schreiber", "X-BitsOS-Serve=serve\n"));
    write(&bin.join("skript.desktop"), &desktop("Skript", "schreiber", &format!("TryExec={}\nX-BitsOS-Window=skript\n", bin.join("schreiber").display())));
    write(&bin.join("muschel.desktop"), &desktop("Muschel", "schreiber", "TryExec=/bin/sh\nX-BitsOS-Window=muschel\n"));
    package(&apps, "notizbuch", "notizbuch", &desktop("Notizbuch", "notizbuch", "TryExec=/usr/bin/notizbuch\nX-BitsOS-Window=notizbuch\nX-BitsOS-Serve=dienst\n"), Some("1042\n"));
    package(&apps, "fremdname", "fremdname", &desktop("Fremdname", "fremdname", "TryExec=/usr/bin/fremdname\nX-BitsOS-Window=anders\n"), Some("1043"));
    package(&apps, "ohneid", "ohneid", &desktop("Ohne Id", "ohneid", "TryExec=/usr/bin/ohneid\nX-BitsOS-Window=ohneid\n"), None);
    let skript = apps.join("skriptpaket/1/root/usr/bin/skriptpaket");
    package(&apps, "skriptpaket", "skriptpaket", &desktop("Skriptpaket", "skriptpaket", "TryExec=/bin/skriptpaket\nX-BitsOS-Window=skriptpaket\n"), Some("1044"));
    script(&skript);
    Roots { bin, apps, path: String::new(), steam: None, wine: None }
}

pub(crate) fn index(name: &str) -> (PathBuf, Index) {
    let root = scratch(name);
    let ix = scan(&roots(&root), &exe).index;
    (root, ix)
}

/// The stick's program and an installed package's get a window, each tied to its program file as the kernel will
/// name it; a relative TryExec, bitscomp's own id, a script, a stick program outside the stick's folder, a package
/// window that is not the package's name and a package without its id get none, each with a note; a service needs a
/// window.
#[test]
fn the_stick_and_installed_packages_give_windows_with_their_keys() {
    let root = scratch("pwin-keys");
    let s = scan(&roots(&root), &exe);
    let mut with: Vec<(&str, &str)> = s.index.entries.iter().filter_map(|e| e.window.as_ref().map(|w| (e.id.as_str(), w.id.as_str()))).collect();
    with.sort();
    assert_eq!(with, [("notizbuch", "notizbuch"), ("progwin-demo", "progwin-demo")], "{:#?}", s.notes);
    let demo = s.index.entries.iter().find(|e| e.id == "progwin-demo").unwrap().window.clone().unwrap();
    let demo_exe = root.join("bin/progwin-demo").to_string_lossy().into_owned();
    assert_eq!(demo.program, crate::pwin::entry::Program::Stick(demo_exe.clone()));
    let note = s.index.entries.iter().find(|e| e.id == "notizbuch").unwrap().window.clone().unwrap();
    let m = std::fs::metadata(root.join("apps/notizbuch/1/root/usr/bin/notizbuch")).unwrap();
    assert_eq!(note.program, crate::pwin::entry::Program::Package { file: (m.dev(), m.ino()), id: 1042, path: "/usr/bin/notizbuch".into() });
    let notes = s.notes.join("\n");
    for why in [
        "needs TryExec with the program's absolute path",
        "is bitscomp's own",
        "X-BitsOS-Serve without X-BitsOS-Window",
        "schreiber is a script",
        "/bin/sh is not in the stick's folder",
        "a package's window is its name fremdname",
        "its program id",
        "/bin/skriptpaket is a script",
    ] {
        assert!(notes.contains(why), "{why}: {notes}");
    }
    // The services: the stick's program directly, the package's through bitsrun in its own view; each once.
    let (mut wanted, twice) = crate::pwin::serve::wanted(&s.index, &HashSet::new());
    assert!(twice.is_empty(), "{twice:?}");
    wanted.sort();
    let serve = |a: &[&str]| a.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    assert_eq!(wanted, [
        ("notizbuch".to_string(), crate::library::BITSRUN.to_string(), serve(&["--exec", "/usr/bin/notizbuch", "notizbuch", "dienst"])),
        ("progwin-demo".to_string(), demo_exe, serve(&["serve", "--leise"])),
    ]);
    let running = HashSet::from(["progwin-demo".to_string(), "notizbuch".to_string()]);
    let (start, twice) = crate::pwin::serve::wanted(&s.index, &running);
    assert!(start.is_empty() && twice.is_empty(), "a service starts once per session: {start:?} {twice:?}");
}

/// Two entries naming one window with a service (a stick program beside the installed package of that name) start
/// one service, not two on one data folder; the other is named with both programs, and once only.
#[test]
fn one_window_id_starts_one_service() {
    let root = scratch("pwin-serve-twice");
    let r = roots(&root);
    let stick = r.bin.join("notizbuch");
    program(&stick);
    write(&r.bin.join("notiz.desktop"), &desktop("Notiz", "notizbuch", &format!("TryExec={}\nX-BitsOS-Window=notizbuch\nX-BitsOS-Serve=serve\n", stick.display())));
    let s = scan(&r, &exe);
    let windows = s.index.entries.iter().filter(|e| e.window.as_ref().is_some_and(|w| w.id == "notizbuch")).count();
    assert_eq!(windows, 2, "both entries name the window: {:#?}", s.notes);
    let (start, twice) = crate::pwin::serve::wanted(&s.index, &HashSet::new());
    assert_eq!(start.iter().filter(|w| w.0 == "notizbuch").count(), 1, "{start:?}");
    assert_eq!(twice.len(), 1, "{twice:?}");
    let stick_s = stick.to_string_lossy();
    assert!(twice[0].starts_with("window=notizbuch ") && twice[0].contains(&*stick_s) && twice[0].contains("/usr/bin/notizbuch"), "{twice:?}");
    let (_d, mut app) = crate::pwin::tests::new_app();
    app.library = std::sync::Arc::new(s.index);
    app.pwin_serve(0);
    let (start, twice) = crate::pwin::serve::wanted(&app.library, &app.pwin.serving);
    assert!(start.is_empty() && twice.is_empty(), "the second entry is named once: {start:?} {twice:?}");
}

/// The label BitsOS's kernel writes for program `id` running file (dev, ino) at `path` (`own`: a view of its own,
/// where the path is empty).
pub(crate) fn label(id: u32, native: bool, (dev, ino): (u64, u64), path: &str) -> Vec<u8> {
    format!("bitsos:program:2:{id}:{}:{dev}:{ino}:{path}", if native { "init" } else { "own" }).into_bytes()
}

pub(crate) fn file_of(p: &Path) -> (u64, u64) {
    let m = std::fs::metadata(p).unwrap();
    (m.dev(), m.ino())
}

/// Only the session's uid gets in, with a program the kernel names: the stick's by its very file at its path, a
/// package's by its file and the package's program id, in its own view; another uid, no peer, no record (a Linux
/// host), a record this desktop cannot read, MCP's run, another file at the stick program's path, a package's file
/// run under another program id, another file with the package's id, and a program no entry names are refused,
/// each with its reason.
#[test]
fn the_judge_lets_in_only_the_programs_the_library_names() {
    let (root, ix) = index("pwin-judge");
    let demo = root.join("bin/progwin-demo");
    let demo_s = demo.to_string_lossy().into_owned();
    let pkg_file = file_of(&root.join("apps/notizbuch/1/root/usr/bin/notizbuch"));
    let at = |p: &str| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    let stick = label(7, true, file_of(&demo), &demo_s);
    let ok = judge(Some((99, 1000)), 1000, Some(&stick), at, &ix).unwrap();
    assert_eq!(ok, Judged { pid: 99, exe: demo_s.clone(), windows: vec![Allowed { window: "progwin-demo".into(), entry: "progwin-demo".into(), name: "Probe".into(), serve: true }] });
    let viewed = label(1042, false, pkg_file, "");
    let ok = judge(Some((98, 1000)), 1000, Some(&viewed), at, &ix).unwrap();
    assert_eq!(ok, Judged { pid: 98, exe: "/usr/bin/notizbuch".into(), windows: vec![Allowed { window: "notizbuch".into(), entry: "notizbuch".into(), name: "Notizbuch".into(), serve: true }] });
    let other = file_of(&root.join("apps/fremdname/1/root/usr/bin/fremdname"));
    let cases: Vec<(Option<(i32, u32)>, Option<Vec<u8>>, &str)> = vec![
        (None, Some(stick.clone()), "names no peer"),
        (Some((99, 1001)), Some(stick.clone()), "not as this session's uid 1000"),
        (Some((99, 1000)), None, "keeps no record"),
        (Some((99, 1000)), Some(b"bitsos:program:3:7:init:1:2:/x".to_vec()), "cannot read"),
        (Some((99, 1000)), Some(label(usys::label::MCP_PROGRAM, true, file_of(&demo), &demo_s)), "MCP's run"),
        (Some((99, 1000)), Some(label(usys::label::MCP_PROGRAM, false, pkg_file, "")), "MCP's run"),
        (Some((99, 1000)), Some(label(7, true, (1, 2), &demo_s)), "which no .desktop file"),
        (Some((99, 1000)), Some(label(7, false, file_of(&demo), "")), "which no .desktop file"),
        (Some((99, 1000)), Some(label(1043, false, pkg_file, "")), "of program 1043"),
        (Some((99, 1000)), Some(label(1042, false, other, "")), "which no .desktop file"),
        (Some((99, 1000)), Some(label(7, true, file_of(&root.join("bin/schreiber")), &root.join("bin/schreiber").to_string_lossy())), "schreiber, which no"),
    ];
    for (cred, l, why) in cases {
        let r = judge(cred, 1000, l.as_deref(), at, &ix);
        assert!(r.as_ref().is_err_and(|e| e.contains(why)), "{why}: {r:?}");
    }
}

/// A window's service starts only when bitscomp runs as the session's uid 1000: as another uid the keeper starts
/// nothing and says why, and the window counts as asked for (not asked again on every new index).
#[test]
fn a_service_starts_as_uid_1000_only() {
    let (_root, ix) = index("pwin-serve-uid");
    let (_d, mut app) = crate::pwin::tests::new_app();
    app.library = std::sync::Arc::new(ix);
    let marker = scratch("pwin-serve-marker").join("ran");
    let r = crate::bench_serve::keeper(0, "probe", "/bin/sh".into(), vec!["-c".into(), format!("touch {}", marker.display())], "wl-x");
    assert!(r.as_ref().is_err_and(|e| e.contains("as uid 0 (only the session's uid 1000)")), "{r:?}");
    app.pwin_serve(0);
    assert_eq!(app.pwin.serving, HashSet::from(["progwin-demo".to_string(), "notizbuch".to_string()]));
    // As uid 1000 it runs (exit 1: another one runs, not restarted).
    crate::bench_serve::keeper(1000, "probe", "/bin/sh".into(), vec!["-c".into(), format!("touch {}; exit 1", marker.display())], "wl-x").unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while !marker.exists() {
        assert!(Instant::now() < end, "the kept program did not run within 20 s");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A kept service ends with the thread that keeps it, which ends with bitscomp: a bitscomp started again in the
/// same boot finds no old service beside the one it starts.
#[test]
fn a_kept_service_ends_with_its_keeper() {
    use std::os::unix::process::ExitStatusExt;
    let mut child = std::thread::spawn(|| crate::bench_serve::command(Path::new("sleep"), &["60".to_string()], "wl-x").spawn().unwrap()).join().unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < end, "the service outlived its keeper by 20 s");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
}

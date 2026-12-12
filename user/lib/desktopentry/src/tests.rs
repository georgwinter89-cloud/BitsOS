//! Host tests of the `.desktop` reader (moved from bitscomp's library_tests.rs in wave 60) and of the launch commands.

use crate::*;
use std::path::{Path, PathBuf};

fn desktop(name: &str, exec: &str, extra: &str) -> String {
    format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n{extra}")
}

/// A fresh scratch folder under the build's target folder (never outside the worktree).
fn scratch(name: &str) -> PathBuf {
    let target = option_env!("CARGO_TARGET_DIR").map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"), PathBuf::from);
    let d = target.join("desktopentry-tests").join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn desktop_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "desktop")).collect();
    v.sort();
    v
}

/// A desktop file's fields are read with the German name first and an entry not meant for BitsOS says why
#[test]
fn desktop_entry_fields_and_german_names() {
    let t = "# c\n[Desktop Entry]\nType=Application\nName=Text Editor\nName[de]=Texteditor\nName[de_DE]=Texteditor DE\n\
             GenericName[de]=Textbearbeitung\nComment=Edit\nIcon=org.x.Editor\nExec=editor --new %U\nTryExec=editor\n\
             Terminal=false\nCategories=Utility;TextEditor;\nKeywords=text;edit;\nKeywords[de]=Text;Schreiben\\;Lesen;\n\
             StartupWMClass=org.x.Editor\nActions=new-window;\nOnlyShowIn=GNOME;BitsOS;\n\n[Desktop Action new-window]\nName=New\nExec=editor\n";
    let e = parse(t.as_bytes(), "/x.desktop").unwrap();
    assert_eq!(e.name, "Texteditor DE");
    assert_eq!(e.generic, "Textbearbeitung");
    assert_eq!(e.exec, ["editor", "--new"]);
    assert_eq!(e.keywords, ["Text", "Schreiben;Lesen"]);
    assert_eq!(e.categories, ["Utility", "TextEditor"]);
    assert_eq!(e.wm_class, "org.x.Editor");
    assert_eq!(e.actions, ["new-window"]);
    assert_eq!(e.try_exec, "editor");
    assert_eq!(e.not_shown(), None);
    let hide = |extra: &str| parse(desktop("A", "a", extra).as_bytes(), "").unwrap().not_shown();
    assert_eq!(hide("NoDisplay=true\n"), Some("NoDisplay=true"));
    assert_eq!(hide("Hidden=true\n"), Some("Hidden=true"));
    assert_eq!(hide("OnlyShowIn=KDE;\n"), Some("OnlyShowIn without BitsOS"));
    assert_eq!(hide("NotShowIn=BitsOS;\n"), Some("NotShowIn=BitsOS"));
    assert!(parse(b"[Desktop Entry]\nType=Link\nName=A\nURL=x\n", "").unwrap_err().contains("Type=Link"));
    assert!(parse(b"[Desktop Entry]\nType=Application\nExec=a\n", "").unwrap_err().contains("no Name"));
    // One sloppy line does not take the program out: a bad boolean is false, a bad key is skipped, with warnings.
    let lax = parse(desktop("A", "a", "Terminal=yes\nNoDisplay=1\nX_Bad Key=1\n[Desktop Action x]\nName[=y\n").as_bytes(), "").unwrap();
    assert!(!lax.terminal && !lax.no_display);
    assert_eq!(lax.warnings.len(), 4, "{:?}", lax.warnings);
}

/// Exec is split with its quoting and field codes as the Desktop Entry Specification says
#[test]
fn exec_quoting_and_field_codes_as_the_spec_says() {
    let ex = |s: &str| exec_args(&unescape(s), "ic", "Name X", "/a/b.desktop");
    assert_eq!(ex("foo %f").unwrap(), ["foo"]);
    assert_eq!(ex("\"/opt/my app/bin\" --x %U").unwrap(), ["/opt/my app/bin", "--x"]);
    // The value's own escapes first (\\ -> \), then the quoting: `\"` inside quotes is a quote.
    assert_eq!(ex(r#"sh -c "echo \\"hi\\" \\$HOME \\\\""#).unwrap(), ["sh", "-c", r#"echo "hi" $HOME \"#]);
    assert_eq!(ex("printf 100%%").unwrap(), ["printf", "100%"]);
    assert_eq!(ex("app %i").unwrap(), ["app", "--icon", "ic"]);
    assert_eq!(exec_args("app %i", "", "n", "").unwrap(), ["app"]);
    assert_eq!(ex("app --name=%c %k").unwrap(), ["app", "--name=Name X", "/a/b.desktop"]);
    assert_eq!(ex("app %d %D %n %N %v %m %F").unwrap(), ["app"]);
    assert_eq!(ex("app --file=%f").unwrap(), ["app", "--file="]);
    assert_eq!(ex("app \"\"").unwrap(), ["app", ""]);
    assert_eq!(ex("app \"100%%\"").unwrap(), ["app", "100%"]);
    assert_eq!(ex("  a\\s  b ").unwrap(), ["a", "b"]);
    assert!(ex("app %z").unwrap_err().contains("%z"));
    assert!(ex("app \"open").unwrap_err().contains("unterminated"));
    assert!(ex("app %").is_err());
    // Field codes inside quotes (forbidden by the spec, read as glib reads them).
    assert_eq!(ex("sh -c \"foo %U\"").unwrap(), ["sh", "-c", "foo "]);
    assert_eq!(ex("sh -c \"run %c %k %i\"").unwrap(), ["sh", "-c", "run Name X /a/b.desktop --icon ic"]);
    assert_eq!(ex("app \"%f\" \"%F\"x").unwrap(), ["app", "x"], "a quoted code alone leaves no argument");
    assert_eq!(ex("app \"printf %s\"").unwrap(), ["app", "printf %s"], "an unknown code inside quotes is kept");
}

/// A hostile desktop file (too large, not UTF-8, broken groups) is refused with a reason, never a panic
#[test]
fn hostile_desktop_files_are_refused_without_a_panic() {
    let big = desktop("A", "a", &format!("Comment={}\n", "x".repeat(MAX_BYTES)));
    assert!(parse(big.as_bytes(), "").unwrap_err().contains("larger"), "64 KiB + 1");
    let mut exact = desktop("A", "a", "Comment=");
    exact.push_str(&"x".repeat(MAX_BYTES - exact.len() - 1));
    exact.push('\n');
    assert_eq!(exact.len(), MAX_BYTES);
    assert!(parse(exact.as_bytes(), "").is_ok(), "exactly 64 KiB is read");
    let mut bin = desktop("A", "a", "").into_bytes();
    bin.extend_from_slice(&[0xff, 0xfe, 0, 1, 0x80]);
    assert!(parse(&bin, "").unwrap_err().contains("UTF-8"));
    assert!(parse(format!("[Desktop Entry]\nName={}\n", "y".repeat(1 << 20)).as_bytes(), "").is_err(), "a line of 1 MiB");
    assert!(parse(desktop("A", "app \"open", "").as_bytes(), "").unwrap_err().contains("unterminated"));
    let mut groups = desktop("A", "a", "");
    for i in 0..10_000 {
        groups.push_str(&format!("[G{i}]\n"));
    }
    assert!(parse(groups.as_bytes(), "").is_err(), "10 000 groups");
    let mut lines = desktop("A", "a", "");
    lines.push_str(&"#\n".repeat(MAX_LINES));
    assert!(parse(lines.as_bytes(), "").unwrap_err().contains("lines"));
    for bad in ["Name=A\n[Desktop Entry]\n", "[Other]\nA=b\n", "[Desktop Entry\nType=Application\n", "[Desktop Entry]\nno equals\n",
        "[Desktop Entry]\n[Desktop Entry]\n", "[Desktop Entry]\nKey With Space=1\n", "", "\0\0\0"] {
        assert!(parse(bad.as_bytes(), "").is_err(), "{bad:?}");
    }
}

/// Every `.desktop` file of the build host, copied into a scratch folder: none may panic.
#[test]
fn corpus_of_the_build_hosts_desktop_files() {
    let src = Path::new("/usr/share/applications");
    let dir = scratch("apps-corpus");
    let mut n = 0;
    for e in std::fs::read_dir(src).expect("the build host has /usr/share/applications").flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "desktop") && std::fs::copy(&p, dir.join(e.file_name())).is_ok() {
            n += 1;
        }
    }
    let (mut ok, mut refused, mut hidden) = (0, 0, 0);
    for p in desktop_files(&dir) {
        let bytes = std::fs::read(&p).unwrap();
        match parse(&bytes, &p.to_string_lossy()) {
            Ok(e) if e.not_shown().is_some() => hidden += 1,
            Ok(_) => ok += 1,
            Err(e) => {
                refused += 1;
                println!("refused {}: {e}", p.file_name().unwrap().to_string_lossy());
            }
        }
    }
    println!("desktop corpus: {n} files, {ok} accepted, {refused} refused, {hidden} not shown (NoDisplay/Hidden/OnlyShowIn)");
    assert!(n > 0 && ok > 0 && hidden > 0, "{n} {ok} {hidden}");
    assert_eq!(ok + refused + hidden, n);
    let _ = std::fs::remove_dir_all(&dir);
}


/// MimeType is read and exec_with fills the file codes (%f one file, %F all, inside quotes as one argument with each name quoted for the shell) and tells an Exec without a file code
#[test]
fn mime_types_and_the_file_codes_open_files() {
    let e = parse(desktop("Bild", "viewer --new %F", "MimeType=image/png;image/jpeg;\n").as_bytes(), "/a.desktop").unwrap();
    assert_eq!(e.mime_types, ["image/png", "image/jpeg"]);
    assert_eq!(e.exec, ["viewer", "--new"], "the library's own start keeps no file");
    let files = ["/data/Bilder/a b.png".to_string(), "/data/x.jpg".to_string()];
    assert_eq!(e.exec_with(&files).unwrap().unwrap(), ["viewer", "--new", "/data/Bilder/a b.png", "/data/x.jpg"]);
    let one = parse(desktop("A", "app --file=%f", "").as_bytes(), "").unwrap();
    assert_eq!(one.exec_with(&files).unwrap().unwrap(), ["app", "--file=/data/Bilder/a b.png"], "%f takes the first file only");
    let url = parse(desktop("A", "app %U --x", "").as_bytes(), "").unwrap();
    assert_eq!(url.exec_with(&files[..1]).unwrap().unwrap(), ["app", "/data/Bilder/a b.png", "--x"], "a path where a URL may stand");
    let quoted = parse(desktop("A", "sh -c \"open %F\"", "").as_bytes(), "").unwrap();
    assert_eq!(quoted.exec_with(&files).unwrap().unwrap(), ["sh", "-c", "open '/data/Bilder/a b.png' '/data/x.jpg'"]);
    let none = parse(desktop("A", "app --start", "").as_bytes(), "").unwrap();
    assert_eq!(none.exec_with(&files).unwrap(), None, "an Exec without a file code opens no file");
    let k = parse(desktop("A", "app %k %f", "").as_bytes(), "/apps/x.desktop").unwrap();
    assert_eq!(k.exec_with(&files[1..]).unwrap().unwrap(), ["app", "/apps/x.desktop", "/data/x.jpg"]);
}

/// A file code inside a quoted `sh -c` hands the shell each name as one word: a name with `$(..)`, `;`, a quote or spaces is never run as code
#[test]
fn file_names_inside_a_quoted_shell_command_are_never_code() {
    let d = scratch("shell-names");
    let files: Vec<String> = ["$(touch geschafft)", "a;touch geschafft;.txt", "it's a b", "\"; touch geschafft; \""].iter().map(|n| d.join(n).display().to_string()).collect();
    let e = parse(desktop("A", "sh -c \"printf '[%%s]' %F\"", "MimeType=text/plain;\n").as_bytes(), "").unwrap();
    let argv = e.exec_with(&files).unwrap().unwrap();
    let out = std::process::Command::new(&argv[0]).args(&argv[1..]).current_dir(&d).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let want: String = files.iter().map(|f| format!("[{f}]")).collect();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), want, "each name arrives whole, as it is");
    assert!(!d.join("geschafft").exists(), "no name ran as a command");
    let _ = std::fs::remove_dir_all(&d);
}

/// A package's program starts through bitsrun with its path in the package's view and a stick launcher through sh, each refused when it is not there
#[test]
fn launch_commands_of_packages_and_stick_launchers() {
    let d = scratch("launch");
    let root = d.join("cur/root");
    std::fs::create_dir_all(root.join("usr/bin")).unwrap();
    std::fs::write(root.join("usr/bin/viewer"), "").unwrap();
    std::fs::create_dir_all(root.join("opt/app")).unwrap();
    std::fs::write(root.join("opt/app/run"), "").unwrap();
    assert_eq!(package_root(&d.join("cur")), root, "format 2: the root tree");
    assert_eq!(package_root(&root.join("usr")), root.join("usr"), "no root folder: the generation itself");
    let exe = |p: &Path| p.is_file();
    let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(package_argv(&root, "bild", &args(&["viewer", "/data/a.png"]), &exe).unwrap(), ["/bin/bitsrun", "--exec", "/usr/bin/viewer", "bild", "/data/a.png"]);
    assert_eq!(package_argv(&root, "app", &args(&["/opt/app/run"]), &exe).unwrap(), ["/bin/bitsrun", "--exec", "/opt/app/run", "app"]);
    assert!(package_argv(&root, "app", &args(&["missing"]), &exe).unwrap_err().contains("not in the package"));
    assert!(package_argv(&root, "app", &args(&["../../etc/x"]), &exe).is_err(), "no way out of the tree");
    assert!(package_argv(&root, "app", &[], &exe).is_err());
    let bin = d.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("libreoffice"), "").unwrap();
    assert_eq!(stick_argv(&bin, &args(&["libreoffice", "draw"]), &exe).unwrap(), ["/bin/sh".to_string(), bin.join("libreoffice").display().to_string(), "draw".into()]);
    assert!(stick_argv(&bin, &args(&["brave"]), &exe).unwrap_err().contains("not there"));
    let _ = std::fs::remove_dir_all(&d);
}

/// Links in a package's tree are followed from its root, never from BitsOS's own `/`, and a way out or a loop is refused
#[test]
fn links_resolve_inside_the_package_root() {
    use std::os::unix::fs::symlink;
    let d = scratch("links");
    let root = d.join("root");
    std::fs::create_dir_all(root.join("usr/share/app")).unwrap();
    std::fs::write(root.join("usr/share/app/run"), "").unwrap();
    std::fs::create_dir_all(root.join("usr/bin")).unwrap();
    symlink("/usr/share/app/run", root.join("usr/bin/abs")).unwrap();
    symlink("../share/app/run", root.join("usr/bin/rel")).unwrap();
    symlink("share", root.join("usr/lnk")).unwrap();
    symlink("/../../usr/share/app/run", root.join("usr/bin/rooted")).unwrap();
    symlink("../../../etc/passwd", root.join("usr/bin/up")).unwrap();
    symlink("me", root.join("usr/bin/me")).unwrap();
    symlink("/etc/hostname", root.join("usr/bin/host")).unwrap();
    let real = root.join("usr/share/app/run");
    assert_eq!(resolve(&root, "/usr/bin/abs"), Ok(real.clone()), "an absolute target counts from the root");
    assert_eq!(resolve(&root, "usr/bin/rel"), Ok(real.clone()), "a relative one from the link's folder");
    assert_eq!(resolve(&root, "/usr/lnk/app/run"), Ok(real), "a linked folder on the way");
    assert_eq!(resolve(&root, "/usr/bin/rooted"), Err(Refused::Leaves("/../../usr/share/app/run".into())), "any climb above the root is refused, also one Linux would keep at /");
    assert_eq!(resolve(&root, "/usr/bin/up"), Err(Refused::Leaves("../../../etc/passwd".into())));
    assert_eq!(resolve(&root, "/usr/bin/me"), Err(Refused::Loop));
    assert_eq!(resolve(&root, "/usr/bin/host"), Err(Refused::Missing), "the host's /etc is not the package's");
    assert_eq!(resolve(&root, "/usr/share/app/run/x"), Err(Refused::Missing), "a file is no folder");
    // Linux's walk: `..` and `.` after a file are ENOTDIR, also inside a link's target.
    assert_eq!(resolve(&root, "/usr/share/app/run/../run"), Err(Refused::Missing), "no way back up through a file");
    assert_eq!(resolve(&root, "/usr/share/app/run/."), Err(Refused::Missing));
    symlink("../share/app/run/../run", root.join("usr/bin/through")).unwrap();
    assert_eq!(resolve(&root, "usr/bin/through"), Err(Refused::Missing), "nor in a link's target");
    assert_eq!(resolve(&root, "/usr/share/./app/../app/run"), Ok(root.join("usr/share/app/run")), "through folders both are fine");
    // A chain of exactly MAX_LINKS links is followed, one more is a loop (Linux's ELOOP).
    for i in 0..=MAX_LINKS {
        symlink(format!("c{}", i + 1), root.join(format!("usr/bin/c{i}"))).unwrap();
    }
    std::fs::write(root.join(format!("usr/bin/c{}", MAX_LINKS + 1)), "").unwrap();
    assert_eq!(resolve(&root, "usr/bin/c1"), Ok(root.join(format!("usr/bin/c{}", MAX_LINKS + 1))));
    assert_eq!(resolve(&root, "usr/bin/c0"), Err(Refused::Loop));
    let exe = |p: &Path| p.is_file();
    assert_eq!(in_root(&root, "/usr/bin/abs", &exe), Ok(root.join("usr/bin/abs")), "the link's own path is what bitsrun starts");
    assert!(in_root(&root, "up", &exe).unwrap_err().contains("links out of the package"));
    assert!(in_root(&root, "me", &exe).unwrap_err().contains("link loop"));
    let _ = std::fs::remove_dir_all(&d);
}

/// At the view's root only its own links (/bin, /sbin to usr/bin, /lib, /lib64 to usr/lib, /lib32 with a usr/lib32)
/// and the folders it shows are there, so a package's check finds what bitsrun's view finds, and nothing else
#[test]
fn links_through_the_views_own_folders() {
    use std::os::unix::fs::symlink;
    let d = scratch("viewlinks");
    let root = d.join("root");
    std::fs::create_dir_all(root.join("usr/bin")).unwrap();
    std::fs::create_dir_all(root.join("usr/lib")).unwrap();
    std::fs::write(root.join("usr/bin/real"), "").unwrap();
    std::fs::write(root.join("usr/lib/ld.so"), "").unwrap();
    symlink("/bin/real", root.join("usr/bin/via-bin")).unwrap();
    symlink("/sbin/real", root.join("usr/bin/via-sbin")).unwrap();
    symlink("/lib64/ld.so", root.join("usr/bin/via-lib64")).unwrap();
    symlink("../../lib/ld.so", root.join("usr/bin/via-lib")).unwrap();
    let real = root.join("usr/bin/real");
    assert_eq!(resolve(&root, "usr/bin/via-bin"), Ok(real.clone()), "the package has no bin/: the view's /bin is usr/bin");
    assert_eq!(resolve(&root, "usr/bin/via-sbin"), Ok(real.clone()));
    assert_eq!(resolve(&root, "usr/bin/via-lib64"), Ok(root.join("usr/lib/ld.so")));
    assert_eq!(resolve(&root, "usr/bin/via-lib"), Ok(root.join("usr/lib/ld.so")), "a relative climb to the root meets the view's /lib too");
    // The tree's own bin/ and other top-level folders are not in the view.
    std::fs::create_dir_all(root.join("bin")).unwrap();
    std::fs::write(root.join("bin/hidden"), "").unwrap();
    std::fs::create_dir_all(root.join("extra")).unwrap();
    std::fs::write(root.join("extra/x"), "").unwrap();
    std::fs::create_dir_all(root.join("opt/app")).unwrap();
    std::fs::write(root.join("opt/app/run"), "").unwrap();
    assert_eq!(resolve(&root, "/bin/hidden"), Err(Refused::Missing), "the view's /bin is usr/bin, not the tree's bin/");
    assert_eq!(resolve(&root, "/extra/x"), Err(Refused::Missing), "the view leaves extra/ out");
    assert_eq!(resolve(&root, "/opt/app/run"), Ok(root.join("opt/app/run")));
    // /lib32 is there only with a usr/lib32 folder.
    std::fs::create_dir_all(root.join("lib32")).unwrap();
    std::fs::write(root.join("lib32/ld.so"), "").unwrap();
    assert_eq!(resolve(&root, "/lib32/ld.so"), Err(Refused::Missing), "no usr/lib32: no /lib32 in the view");
    std::fs::create_dir_all(root.join("usr/lib32")).unwrap();
    std::fs::write(root.join("usr/lib32/ld.so"), "").unwrap();
    assert_eq!(resolve(&root, "/lib32/ld.so"), Ok(root.join("usr/lib32/ld.so")));
    // A loop through a view link counts it as a link, as the kernel does.
    symlink("/bin/loop", root.join("usr/bin/loop")).unwrap();
    assert_eq!(resolve(&root, "usr/bin/loop"), Err(Refused::Loop));
    // bitsrun takes `--exec` in usr/: a program named in /bin is started by its place there.
    let exe = |p: &Path| p.is_file();
    let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(package_argv(&root, "app", &args(&["/bin/real"]), &exe).unwrap(), ["/bin/bitsrun", "--exec", "/usr/bin/real", "app"]);
    assert_eq!(package_argv(&root, "app", &args(&["via-bin"]), &exe).unwrap(), ["/bin/bitsrun", "--exec", "/usr/bin/via-bin", "app"]);
    assert!(in_root(&root, "hidden", &exe).unwrap_err().contains("not in the package"), "a bare name is looked for in usr/bin only");
    assert!(in_root(&root, "/extra/x", &exe).unwrap_err().contains("not in the package"));
    let _ = std::fs::remove_dir_all(&d);
}

/// FP-1's keys: `X-BitsOS-Window` gives the window id only when it is one (a path, `..`, capitals or an overlong
/// value is a warning and no window), `X-BitsOS-Serve` the service's words only without codes or quotes; a file
/// without them has neither.
#[test]
fn the_program_window_keys_are_read_strictly() {
    let e = parse(desktop("Notizen", "notizen", "X-BitsOS-Window=notizen\nX-BitsOS-Serve=serve --ruhig\n").as_bytes(), "/n.desktop").unwrap();
    assert_eq!((e.window.as_str(), e.serve.clone()), ("notizen", vec!["serve".to_string(), "--ruhig".into()]));
    assert!(e.warnings.is_empty(), "{:?}", e.warnings);
    let none = parse(desktop("Notizen", "notizen", "").as_bytes(), "/n.desktop").unwrap();
    assert!(none.window.is_empty() && none.serve.is_empty());
    for bad in ["..", ".", "../ctxd", "a/b", "Notizen", "-x", "", &"n".repeat(MAX_WINDOW_ID + 1), "n\\sx"] {
        let e = parse(desktop("N", "n", &format!("X-BitsOS-Window={bad}\n")).as_bytes(), "/n.desktop").unwrap();
        assert!(e.window.is_empty(), "{bad}");
        assert!(e.warnings.iter().any(|w| w.contains("is no window id")), "{bad}: {:?}", e.warnings);
    }
    assert!(window_id_ok(&"n".repeat(MAX_WINDOW_ID)) && window_id_ok("9.x_y-z"));
    for bad in ["", "serve %f", "serve \"x\"", "serve 'x'", "a\\\\b", &"w ".repeat(17), &"w".repeat(257)] {
        let e = parse(desktop("N", "n", &format!("X-BitsOS-Serve={bad}\n")).as_bytes(), "/n.desktop").unwrap();
        assert!(e.serve.is_empty(), "{bad}");
        assert!(e.warnings.iter().any(|w| w.starts_with("X-BitsOS-Serve")), "{bad}: {:?}", e.warnings);
    }
    // A key of another group is not the entry's.
    let other = parse(desktop("N", "n", "[Desktop Action x]\nName=X\nExec=n\nX-BitsOS-Window=n\n").as_bytes(), "/n.desktop").unwrap();
    assert!(other.window.is_empty());
}

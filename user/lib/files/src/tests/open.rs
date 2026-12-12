use super::{disk, put};
use crate::{Candidate, Globs, Opens, Sources, choices};
use std::ffi::OsString;
use std::path::Path;

fn sources(d: &Path) -> Sources {
    Sources { data_dirs: vec![d.join("share-home"), d.join("share")], config_home: d.join("config"), config_dirs: vec![d.join("xdg")], desktops: vec!["BitsOS".into()] }
}

fn argv(v: &[OsString]) -> Vec<String> {
    v.iter().map(|a| a.to_string_lossy().into_owned()).collect()
}

/// A library program read from desktop file `desktop` (its id the file's stem), started by `head`, its Exec `line`.
fn program(desktop: &str, name: &str, head: &[&str], line: &str, mime: &[&str]) -> Candidate {
    Candidate {
        id: desktop.trim_end_matches(".desktop").to_lowercase(),
        name: name.into(),
        desktop_ids: vec![desktop.into()],
        mime_types: mime.iter().map(|m| m.to_string()).collect(),
        opens: Opens::Exec { head: head.iter().map(|h| h.to_string()).collect(), line: line.into(), icon: String::new(), location: format!("/apps/{desktop}") },
    }
}

/// Shared-mime-info's globs: the highest weight, then the longest pattern; case ignored unless cs; __NOGLOBS__ takes a type's lower patterns away
#[test]
fn mime_types_from_the_glob_list() {
    let g = Globs::parse("# x\n50:image/jpeg:*.jpg\n50:image/jpeg:*.jpeg\n50:text/x-readme:README*\n80:application/x-tar-gz:*.tar.gz\n50:application/gzip:*.gz\n50:text/x-csrc:*.c:cs\n60:text/x-c++src:*.C:cs\n10:text/x-roff:*.[1-9]\nbroken line\n");
    assert_eq!(g.type_of("Hafen.JPG"), Some("image/jpeg"));
    assert_eq!(g.type_of("a.tar.gz"), Some("application/x-tar-gz"));
    assert_eq!(g.type_of("b.gz"), Some("application/gzip"));
    assert_eq!(g.type_of("x.c"), Some("text/x-csrc"));
    assert_eq!(g.type_of("x.C"), Some("text/x-c++src"));
    assert_eq!(g.type_of("ls.1"), Some("text/x-roff"));
    assert_eq!(g.type_of("ls.x"), None);
    assert_eq!(g.type_of("README.md"), Some("text/x-readme"));
    let d = disk("globs");
    put(&d.join("a/mime/globs2"), "50:image/x-mine:*.mine\n0:image/png:__NOGLOBS__\n");
    put(&d.join("b/mime/globs2"), "50:image/png:*.png\n50:image/x-other:*.mine\n");
    let g = Globs::read(&[d.join("a"), d.join("b"), d.join("none")]).unwrap();
    assert_eq!(g.type_of("x.png"), None, "taken away by the stronger data dir");
    assert_eq!(g.type_of("y.mine"), Some("image/x-mine"));
    let _ = std::fs::remove_dir_all(&d);
}

/// Open with: the library's programs for the file's type, their commands with the file behind what starts them,
/// the mimeapps.list default first (named by desktop file ids, a package twin's stick id too); .exe and .msi
/// through Wine; a Windows program gets the file's Windows path; a broken Exec is a note
#[test]
fn open_with_lists_the_librarys_programs_for_the_type_default_first() {
    let d = disk("open");
    put(&d.join("share/mime/globs2"), "50:image/png:*.png\n50:text/plain:*.txt\n");
    let pkg = ["/bin/bitsrun", "--exec", "/usr/bin/viewer", "bild"];
    let mut all = vec![
        program("org.x.Bild.desktop", "Bildbetrachter", &pkg, "viewer %f", &["image/png", "image/jpeg"]),
        program("org.x.Alt.desktop", "Alt", &pkg, "viewer", &["image/png"]),
        program("draw.desktop", "LibreOffice Draw", &["/bin/sh", "/stick/bin/libreoffice"], "libreoffice draw %F", &["image/png"]),
        program("brave-browser.desktop", "Brave", &["/bin/bitsrun", "--exec", "/opt/brave", "brave-bin"], "brave %U", &["text/html"]),
    ];
    all[3].id = "brave".into();
    all[3].desktop_ids.push("brave.desktop".into());
    let file = d.join("Bilder/Hafen.png");
    put(&file, "");
    let f = file.display().to_string();
    let c = choices(&file, None, &all, &sources(&d)).unwrap();
    assert_eq!(c.mime.as_deref(), Some("image/png"));
    let got: Vec<(&str, &str, bool, Vec<String>)> = c.programs.iter().map(|p| (p.id.as_str(), p.name.as_str(), p.default, argv(&p.argv))).collect();
    assert_eq!(got, [
        ("org.x.bild", "Bildbetrachter", true, vec!["/bin/bitsrun".to_string(), "--exec".into(), "/usr/bin/viewer".into(), "bild".into(), f.clone()]),
        ("draw", "LibreOffice Draw", false, vec!["/bin/sh".to_string(), "/stick/bin/libreoffice".into(), "draw".into(), f.clone()]),
    ], "no Exec without a file code, nothing of another type; {:?}", c.notes);
    put(&d.join("config/mimeapps.list"), "[Default Applications]\nimage/png=gone.desktop;draw.desktop;\n[Added Associations]\nimage/png=brave.desktop;\n[Removed Associations]\nimage/png=org.x.Bild.desktop;\n");
    let c = choices(&file, None, &all, &sources(&d)).unwrap();
    let got: Vec<(&str, bool, Vec<String>)> = c.programs.iter().map(|p| (p.name.as_str(), p.default, argv(&p.argv))).collect();
    assert_eq!(got, [
        ("LibreOffice Draw", true, vec!["/bin/sh".to_string(), "/stick/bin/libreoffice".into(), "draw".into(), f.clone()]),
        ("Brave", false, vec!["/bin/bitsrun".to_string(), "--exec".into(), "/opt/brave".into(), "brave-bin".into(), f.clone()]),
    ], "a program the library lacks is passed over, a removed association is gone, the added one (by the stick twin's id) follows");
    put(&d.join("config/mimeapps.list"), "[Default Applications]\nimage/png=brave-browser.desktop;\n");
    let c = choices(&file, None, &all, &sources(&d)).unwrap();
    assert_eq!(c.programs.iter().map(|p| (p.id.as_str(), p.default)).collect::<Vec<_>>(), [("brave", true), ("org.x.bild", false), ("draw", false)], "the package's own id too");
    put(&d.join("config/mimeapps.list"), "[Default Applications]\nimage/png=Draw.desktop;draw;\n");
    let c = choices(&file, None, &all, &sources(&d)).unwrap();
    assert_eq!(c.programs[0].id, "org.x.bild", "desktop file ids are exact, as gio takes them: no other case, no missing .desktop");
    std::fs::remove_file(d.join("config/mimeapps.list")).unwrap();
    // A Windows program whose menu entry names the type gets the file's Windows path; without one, a note.
    all.push(Candidate { id: "wine-paint".into(), name: "Paint".into(), desktop_ids: Vec::new(), mime_types: vec!["image/png".into()], opens: Opens::Windows(vec!["/usr/bin/wine-launch".into(), "paint.lnk".into()]) });
    all.push(program("broken.desktop", "Kaputt", &["/bin/sh", "/stick/bin/k"], "k \"%f", &["image/png"]));
    let c = choices(&file, Some(Ok("D:\\Bilder\\Hafen.png")), &all, &sources(&d)).unwrap();
    let paint = c.programs.iter().find(|p| p.id == "wine-paint").expect("Paint");
    assert_eq!(argv(&paint.argv), ["/usr/bin/wine-launch", "paint.lnk", "D:\\Bilder\\Hafen.png"]);
    assert!(c.programs.iter().all(|p| p.id != "broken") && c.notes.iter().any(|n| n.starts_with("broken: ")), "{:?}", c.notes);
    let c = choices(&file, None, &all, &sources(&d)).unwrap();
    assert!(c.programs.iter().all(|p| p.id != "wine-paint") && c.notes.iter().any(|n| n.starts_with("wine-paint: ") && n.contains("Windows-Pfad")), "{:?}", c.notes);
    // In a Windows room, the reason the file has no Windows path is named in the note (build rule 6).
    let why = laufwerke::PathError::Steps(file.clone());
    let c = choices(&file, Some(Err(&why)), &all, &sources(&d)).unwrap();
    let note = c.notes.iter().find(|n| n.starts_with("wine-paint: ")).expect("a note for Paint");
    assert!(c.programs.iter().all(|p| p.id != "wine-paint") && note.ends_with(&format!(": {why}")), "{note}");
    let exe_file = d.join("Setup.EXE");
    let w = choices(&exe_file, None, &all, &sources(&d)).unwrap();
    assert_eq!(w.programs.len(), 1);
    assert_eq!(argv(&w.programs[0].argv), ["/bin/bitsrun", "--windows", exe_file.to_str().unwrap()]);
    assert!(w.programs[0].default);
    let none = choices(&d.join("x.unbekannt"), None, &all, &sources(&d)).unwrap();
    assert!(none.mime.is_none() && none.programs.is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

/// The mimeapps.list files count in the spec's order (the desktop's own file before the plain one, config home, config dirs, then the data dirs' applications), and a type's parents and aliases from shared-mime-info bring their programs after the type's own
#[test]
fn open_with_follows_the_lookup_order_and_the_parent_types() {
    let d = disk("open-order");
    put(&d.join("share/mime/globs2"), "50:text/x-csrc:*.c\n50:image/png:*.png\n");
    put(&d.join("share/mime/subclasses"), "text/x-csrc text/plain\n# a comment\n");
    put(&d.join("share/mime/aliases"), "text/x-c text/x-csrc\nimage/x-png image/png\n");
    let ed = ["/bin/sh", "/stick/bin/ed"];
    let all = [
        program("code.desktop", "Code", &ed, "ed %f", &["text/x-c"]),
        program("text.desktop", "Text", &ed, "ed %f", &["text/plain"]),
        program("alt.desktop", "Alt", &ed, "ed %f", &["text/plain"]),
    ];
    let file = d.join("main.c");
    put(&file, "");
    let names = |d: &Path| -> Vec<(String, bool)> { choices(&file, None, &all, &sources(d)).unwrap().programs.iter().map(|p| (p.name.clone(), p.default)).collect() };
    let n = |v: &[(&str, bool)]| -> Vec<(String, bool)> { v.iter().map(|(a, b)| (a.to_string(), *b)).collect() };
    assert_eq!(names(&d), n(&[("Code", true), ("Alt", false), ("Text", false)]), "the type's own (by its alias) first, then the parent's by name");
    put(&d.join("share/applications/mimeapps.list"), "[Default Applications]\ntext/plain=alt.desktop;\n[Removed Associations]\ntext/x-csrc=text.desktop;\n");
    assert_eq!(names(&d), n(&[("Code", true), ("Alt", false)]), "a type's own association beats a parent's default; a removal for the type hides it for the parents too");
    put(&d.join("xdg/mimeapps.list"), "[Default Applications]\ntext/x-csrc=alt.desktop;\n");
    assert_eq!(names(&d), n(&[("Alt", true), ("Code", false)]), "a default of the config dirs");
    put(&d.join("config/mimeapps.list"), "[Default Applications]\ntext/x-c=text.desktop;\n");
    assert_eq!(names(&d), n(&[("Text", true), ("Code", false), ("Alt", false)]), "the config home's default (by an alias) is stronger, and a default needs no association");
    put(&d.join("config/bitsos-mimeapps.list"), "[Default Applications]\ntext/x-csrc=code.desktop;\n");
    assert_eq!(names(&d), n(&[("Code", true), ("Alt", false)]), "the desktop's own file before the plain one");
    let _ = std::fs::remove_dir_all(&d);
}

/// The glob matcher: stars anywhere (many of them too), classes with ranges and !, an unclosed bracket as a plain character
#[test]
fn the_glob_matcher_reads_stars_and_classes() {
    let g = Globs::parse("50:a/star:*a*b*c*d*e*f*g*h*z\n50:a/class:x[!0-9]y\n50:a/range:v[a-cx]\n50:a/open:[abc\n50:a/close:k[]]\n");
    assert_eq!(g.type_of("abcdefghz"), Some("a/star"));
    assert_eq!(g.type_of(&"ab".repeat(40)), None, "many stars against a long name that does not match");
    assert_eq!(g.type_of("xqy"), Some("a/class"));
    assert_eq!(g.type_of("x5y"), None);
    assert_eq!(g.type_of("vb"), Some("a/range"));
    assert_eq!(g.type_of("vx"), Some("a/range"));
    assert_eq!(g.type_of("vd"), None);
    assert_eq!(g.type_of("[abc"), Some("a/open"));
    assert_eq!(g.type_of("k]"), Some("a/close"));
}

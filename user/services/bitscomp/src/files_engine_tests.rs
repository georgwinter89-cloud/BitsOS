//! Wave 63 (Georg 28.11.): "Öffnen mit" comes from the library alone. The library's index read from fake folders
//! goes over the wire as bitscomp sends it, and the engine weighs those programs for a file by its type and the
//! person's mimeapps.list: each program's command with the file behind what starts it.

use std::ffi::OsString;

use super::*;
use crate::files_wire::{Frames, ToView, frame};
use crate::library::tests::{exe, scratch, write};

fn argv(v: &[OsString]) -> Vec<String> {
    v.iter().map(|a| a.to_string_lossy().into_owned()).collect()
}

/// The programs the library knows for a picture and a text, the default named by the stick twin's file id, each
/// command with the file; a program without a desktop file is none; a Windows program takes its command
#[test]
fn open_with_weighs_the_librarys_programs_as_bitscomp_sends_them() {
    let d = scratch("open-with");
    let roots = crate::library::mime_tests::roots(&d);
    let sent = crate::files_page::programs_of(&crate::library::scan(&roots, &exe).index);
    let mut f = Frames::default();
    f.fill(&mut &frame(&ToView::Programs(sent.clone()))[..]).unwrap();
    let Some(Ok(ToView::Programs(got))) = f.next::<ToView>() else { panic!("the programs' frame") };
    assert_eq!(got, sent, "the wire carries them whole");
    let all: Vec<Candidate> = got.into_iter().filter_map(candidate).collect();
    assert!(all.iter().all(|c| c.id != "jq"), "a manifest program opens no file");
    write(&d.join("share/mime/globs2"), "50:image/png:*.png\n50:text/plain:*.txt\n");
    write(&d.join("config/mimeapps.list"), "[Default Applications]\nimage/png=brave.desktop;\n");
    let src = bitsfiles::Sources { data_dirs: vec![d.join("share")], config_home: d.join("config"), config_dirs: Vec::new(), desktops: Vec::new() };
    let pic = d.join("Bilder/Hafen.png").display().to_string();
    let c = bitsfiles::choices(pic.as_ref(), None, &all, &src).unwrap();
    let got: Vec<(&str, bool, Vec<String>)> = c.programs.iter().map(|p| (p.id.as_str(), p.default, argv(&p.argv))).collect();
    let bin = |n: &str| roots.bin.join(n).display().to_string();
    assert_eq!(got, [
        ("brave", true, vec!["/bin/bitsrun".into(), "--exec".into(), "/usr/bin/brave".into(), "brave-bin".into(), pic.clone()]),
        ("org.x.bild", false, vec!["/bin/bitsrun".into(), "--exec".into(), "/usr/bin/viewer".into(), "bild".into(), "--neu".into(), pic.clone()]),
        ("draw", false, vec!["/bin/sh".into(), bin("libreoffice"), "draw".into(), pic.clone()]),
    ], "{:?}", c.notes);
    let txt = d.join("brief.txt").display().to_string();
    let c = bitsfiles::choices(txt.as_ref(), None, &all, &src).unwrap();
    let foot: Vec<String> = crate::terminal::TERMINAL.iter().map(|s| s.to_string()).chain(["--app-id=vim".into(), "/bin/sh".into(), bin("vim"), txt.clone()]).collect();
    assert_eq!(c.programs.iter().map(|p| argv(&p.argv)).collect::<Vec<_>>(), [foot], "a terminal program inside the terminal");
    let wine = crate::files_wire::LibProgram { id: "wine-malen".into(), name: "Malen".into(), argv: vec!["wine".into(), "malen.lnk".into()], windows: true, generic: String::new(), keywords: Vec::new(), program: String::new(), mime_types: vec!["image/png".into()], desktop_ids: Vec::new(), file_exec: None };
    assert_eq!(candidate(wine).map(|c| c.opens), Some(Opens::Windows(vec!["wine".into(), "malen.lnk".into()])));
    let _ = std::fs::remove_dir_all(&d);
}

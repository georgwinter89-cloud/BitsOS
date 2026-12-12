use super::*;
use bitsos_install::tar::{EntryKind, Reader};
use std::io::Read;

fn scratch(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("xtask-pkgfile-{what}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A 64x48 PNG's first bytes: the signature and IHDR are all the size reader looks at.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    b.extend_from_slice(&w.to_be_bytes());
    b.extend_from_slice(&h.to_be_bytes());
    b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    b
}

fn inputs(d: &Path) -> (Vec<PathBuf>, PathBuf, PathBuf) {
    std::fs::write(d.join("notizen"), b"\x7fELF fake program").unwrap();
    std::fs::write(d.join("notizen-ctl"), b"#!/bin/sh\necho ctl\n").unwrap();
    std::fs::write(d.join("notizen.desktop"), "[Desktop Entry]\nType=Application\nName=Notizen\nComment=Kleine Notizen\nExec=notizen\nIcon=notizen\nX-BitsOS-Window=notizen\n").unwrap();
    std::fs::write(d.join("notizen.png"), png(64, 48)).unwrap();
    (vec![d.join("notizen"), d.join("notizen-ctl")], d.join("notizen.desktop"), d.join("notizen.png"))
}

/// (path, kind, mode, bytes) of every member, in the archive's order.
fn members(zst: &[u8]) -> Vec<(String, EntryKind, u32, Vec<u8>)> {
    let mut tar = Vec::new();
    ruzstd::decoding::StreamingDecoder::new(zst).unwrap().read_to_end(&mut tar).unwrap();
    let mut r = Reader::new(&tar[..]);
    let mut out = Vec::new();
    while let Some(e) = r.next_entry().unwrap() {
        let mut data = Vec::new();
        (&mut r).take(e.size).read_to_end(&mut data).unwrap();
        out.push((e.path, e.kind, e.mode, data));
    }
    out
}

/// The same inputs give the same bytes (sorted entries, owner and time 0, builddate 0): a rebuilt file is the
/// same file, so its sha256 says whether a program changed.
#[test]
fn the_same_inputs_give_the_same_file() {
    let d = scratch("same");
    let (bins, desk, icon) = inputs(&d);
    let a = Package::of("notizen", "1.0", &bins, Some(&desk), Some(&icon), &[]).unwrap().bytes().unwrap();
    let rev: Vec<PathBuf> = bins.iter().rev().cloned().collect();
    let b = Package::of("notizen", "1.0", &rev, Some(&desk), Some(&icon), &[]).unwrap().bytes().unwrap();
    assert_eq!(a, b, "the order of --bin does not change the file");
    std::fs::write(&bins[1], b"#!/bin/sh\necho ctl 2\n").unwrap();
    let c = Package::of("notizen", "1.0", &bins, Some(&desk), Some(&icon), &[]).unwrap().bytes().unwrap();
    assert_ne!(a, c, "another program file: another package");
    let _ = std::fs::remove_dir_all(&d);
}

/// The layout bitspkg unpacks: `.MTREE` and `.PKGINFO` first, then every folder before its files, the programs
/// executable under usr/bin, the desktop entry and the icon in their hicolor size folder; `.PKGINFO` names the
/// package with `-1` added to a version without release, and `.MTREE` names every file's size and sha256.
#[test]
fn the_file_holds_what_bitspkg_reads() {
    let d = scratch("layout");
    let (bins, desk, icon) = inputs(&d);
    let p = Package::of("notizen", "2.3", &bins, Some(&desk), Some(&icon), &[]).unwrap();
    assert_eq!(p.file_name(), "notizen-2.3-1-x86_64.pkg.tar.zst");
    let m = members(&p.bytes().unwrap());
    let names: Vec<&str> = m.iter().map(|e| e.0.as_str()).collect();
    assert_eq!(
        names,
        [
            ".MTREE",
            ".PKGINFO",
            "usr",
            "usr/bin",
            "usr/bin/notizen",
            "usr/bin/notizen-ctl",
            "usr/share",
            "usr/share/applications",
            "usr/share/applications/notizen.desktop",
            "usr/share/icons",
            "usr/share/icons/hicolor",
            "usr/share/icons/hicolor/64x48",
            "usr/share/icons/hicolor/64x48/apps",
            "usr/share/icons/hicolor/64x48/apps/notizen.png",
        ]
    );
    let get = |n: &str| m.iter().find(|e| e.0 == n).unwrap();
    assert_eq!((get("usr/bin/notizen").2, get("usr/share/applications/notizen.desktop").2, get("usr").1), (0o755, 0o644, EntryKind::Dir));
    let info = String::from_utf8(get(".PKGINFO").3.clone()).unwrap();
    for want in ["pkgname = notizen\n", "pkgver = 2.3-1\n", "pkgdesc = Kleine Notizen\n", "arch = x86_64\n", "builddate = 0\n"] {
        assert!(info.contains(want), "{want:?} in {info}");
    }
    let mut mtree = String::new();
    ruzstd::decoding::StreamingDecoder::new(&get(".MTREE").3[..]).unwrap().read_to_string(&mut mtree).unwrap();
    let bin = &get("usr/bin/notizen").3;
    assert!(mtree.contains(&format!("./usr/bin/notizen time=0.0 mode=755 size={} sha256digest={}\n", bin.len(), sha256_hex(bin))), "{mtree}");
    assert!(mtree.contains(&format!("./.PKGINFO time=0.0 size={} sha256digest={}\n", info.len(), sha256_hex(info.as_bytes()))), "{mtree}");
    let _ = std::fs::remove_dir_all(&d);
}

/// Inputs that would make a package bitspkg refuses, or one Georg would not recognise, are refused before
/// anything is written, each with what to give instead.
#[test]
fn bad_inputs_are_refused_with_a_reason() {
    let d = scratch("bad");
    let (bins, desk, icon) = inputs(&d);
    let cases: Vec<(Result<Package, String>, &str)> = vec![
        (Package::of("Notizen", "1.0", &bins, None, None, &[]), "--name"),
        (Package::of("../x", "1.0", &bins, None, None, &[]), "--name"),
        (Package::of("notizen", "1.0:2", &bins, None, None, &[]), "--version"),
        (Package::of("notizen", "", &bins, None, None, &[]), "--version"),
        (Package::of("notizen", "1.0", &[], None, None, &[]), "--bin"),
        (Package::of("notizen", "1.0", &[bins[0].clone(), bins[0].clone()], None, None, &[]), "twice"),
        (Package::of("notizen", "1.0", &bins, Some(&icon), None, &[]), ".desktop"),
        (Package::of("notizen", "1.0", &bins, Some(&desk), Some(&desk), &[]), "PNG"),
        (Package::of("notizen", "1.0", &[d.join("missing")], None, None, &[]), "missing"),
    ];
    for (r, want) in cases {
        let e = r.unwrap_err();
        assert!(e.contains(want), "{want}: {e}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// Data files the program reads land under its own folder `usr/share/<name>/` at the DEST given, as plain files
/// with their size and sha256 in `.MTREE`, the folders above them made: the program finds them where its package
/// put them.
#[test]
fn data_files_go_under_the_programs_share_folder() {
    let d = scratch("data");
    let (bins, desk, icon) = inputs(&d);
    std::fs::write(d.join("liste.txt"), b"eins\nzwei\n").unwrap();
    std::fs::write(d.join("tabelle"), b"1;2;3\n").unwrap();
    let data = [(d.join("liste.txt"), "liste.txt".to_string()), (d.join("tabelle"), "teil/tabelle.csv".to_string())];
    let p = Package::of("notizen", "1.0", &bins, Some(&desk), Some(&icon), &data).unwrap();
    let m = members(&p.bytes().unwrap());
    let get = |n: &str| m.iter().find(|e| e.0 == n).unwrap_or_else(|| panic!("{n} missing"));
    assert_eq!(get("usr/share/notizen/liste.txt").3, b"eins\nzwei\n");
    assert_eq!((get("usr/share/notizen/teil/tabelle.csv").2, get("usr/share/notizen/teil").1), (0o644, EntryKind::Dir));
    let mut mtree = String::new();
    ruzstd::decoding::StreamingDecoder::new(&get(".MTREE").3[..]).unwrap().read_to_string(&mut mtree).unwrap();
    let want = format!("./usr/share/notizen/liste.txt time=0.0 size=10 sha256digest={}\n", sha256_hex(b"eins\nzwei\n"));
    assert!(mtree.contains(&want), "{mtree}");
    let _ = std::fs::remove_dir_all(&d);
}

/// A DEST that would leave the program's folder (absolute, `..`, a hidden name), that goes deeper than
/// DATA_DEPTH, a data file that is not there or a second file at the same place is refused before anything is
/// written, naming --file.
#[test]
fn data_files_stay_inside_their_folder() {
    let d = scratch("data-bad");
    let (bins, _, _) = inputs(&d);
    std::fs::write(d.join("a"), b"a").unwrap();
    let deep = vec!["x"; DATA_DEPTH + 1].join("/");
    for dest in ["/etc/passwd", "../../bin/sh", "a/../../b", ".hidden", "a//b", "", "a/./b", deep.as_str()] {
        let e = Package::of("notizen", "1.0", &bins, None, None, &[(d.join("a"), dest.to_string())]).unwrap_err();
        assert!(e.contains("--file"), "{dest:?}: {e}");
    }
    let ok = vec!["x"; DATA_DEPTH].join("/");
    assert!(Package::of("notizen", "1.0", &bins, None, None, &[(d.join("a"), ok)]).is_ok(), "DATA_DEPTH deep is fine");
    let e = Package::of("notizen", "1.0", &bins, None, None, &[(d.join("nicht-da"), "a".into())]).unwrap_err();
    assert!(e.contains("nicht-da"), "{e}");
    let twice = [(d.join("a"), "a".to_string()), (d.join("a"), "a".to_string())];
    assert!(Package::of("notizen", "1.0", &bins, None, None, &twice).unwrap_err().contains("twice"));
    let _ = std::fs::remove_dir_all(&d);
}

/// Data files that together pass DATA_LIMIT are refused, counted by their size before any is read (the files
/// here are sparse: they take no disk and would take a gigabyte of memory if read). Without the limit a package
/// too large for bitspkg to check would be made.
#[test]
fn data_files_past_the_limit_are_refused() {
    let d = scratch("data-limit");
    let (bins, _, _) = inputs(&d);
    let half = |n: &str| {
        let f = std::fs::File::create(d.join(n)).unwrap();
        f.set_len(DATA_LIMIT / 2 + 1).unwrap();
        (d.join(n), n.to_string())
    };
    let e = Package::of("notizen", "1.0", &bins, None, None, &[half("a"), half("b")]).unwrap_err();
    assert!(e.contains("--file") && e.contains("MiB"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}

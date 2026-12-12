//! Host tests of package.rs.
use super::*;
use lock::lock_drift;

/// Made honest: two files that cannot be read are not "the same", and a manifest that cannot be read is not an
/// empty one; no manifest at all is.
#[test]
fn unreadable_files_are_errors_not_answers() {
    let d = std::env::temp_dir().join(format!("xt-pkg-honest-{}", std::process::id()));
    crate::util::unstick(&d);
    std::fs::create_dir_all(d.join("user/packaging")).unwrap();
    assert!(manifest_items(&d).unwrap().is_empty());
    std::fs::write(d.join(MANIFEST), "").unwrap();
    crate::util::unreadable(&d.join(MANIFEST));
    assert!(manifest_items(&d).is_err());
    assert!(same_bytes(&d.join("a"), &d.join("b")).is_err());
    std::fs::write(d.join("a"), "x").unwrap();
    std::fs::write(d.join("b"), "x").unwrap();
    assert_eq!(same_bytes(&d.join("a"), &d.join("b")), Ok(true));
    crate::util::unstick(&d);
}

#[test]
fn sha256_vectors() {
    assert_eq!(sha256(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    let two = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    assert_eq!(sha256(two), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
}

#[test]
fn interp_reads_pt_interp() {
    // WY-14: a host program names the host loader; garbage and a static-looking header name none.
    let elf = std::fs::read("/usr/bin/env").expect("the build host is a glibc Linux with coreutils (this test cannot run without it)");
    assert!(interp(&elf).is_some_and(|i| i.starts_with('/') && i.contains("ld-linux")), "{:?}", interp(&elf));
    assert_eq!(interp(b"not an elf"), None);
    assert_eq!(interp(&[0u8; 64]), None);
}

#[test]
fn manifest_parses_and_refuses() {
    let m = parse_manifest("# c\n\ninitrd a  g++:user/x.cc # why\nstick b host:/usr/bin/b\n").unwrap();
    assert_eq!(m[0], Item { place: Place::Initrd, name: "a".into(), source: Source::Gxx("user/x.cc".into()) });
    assert_eq!(m[1], Item { place: Place::Stick, name: "b".into(), source: Source::Host("/usr/bin/b".into()) });
    // WY-1a: a cargo-built program and data at an absolute V2 path.
    let m = parse_manifest("stick c cargo:user/services/c\ndata /usr/share/d/e host:/usr/share/e\n").unwrap();
    assert_eq!(m[0], Item { place: Place::Stick, name: "c".into(), source: Source::Cargo("user/services/c".into()) });
    assert_eq!(m[1], Item { place: Place::Data, name: "/usr/share/d/e".into(), source: Source::Host("/usr/share/e".into()) });
    for bad in ["data rel host:/x", "data / host:/x", "data /a/../b host:/x", "data /a//b host:/x", "data /a cargo:x", "initrd a cargo:/abs", "initrd a cargo:../up"] {
        assert!(parse_manifest(bad).is_err(), "{bad}");
    }
    for bad in ["usb a host:/x", "initrd a/b host:/x", "initrd libz.so.1 host:/x", "initrd a host:x", "initrd a gcc:../x.c", "initrd a gcc:/x.c", "initrd a", "initrd a host:/x\nstick a host:/y"] {
        assert!(parse_manifest(bad).is_err(), "{bad}");
    }
    // YT-2: a tree under \BITSOS2\ and a repository file; a tree and a program may share a name.
    let m = parse_manifest("tree brave host:/var/x\nstick brave file:user/ports/b/brave\n").unwrap();
    assert_eq!(m[0], Item { place: Place::Tree, name: "brave".into(), source: Source::Host("/var/x".into()) });
    assert_eq!(m[1], Item { place: Place::Stick, name: "brave".into(), source: Source::File("user/ports/b/brave".into()) });
    for bad in ["tree bin host:/x", "tree SYS host:/x", "tree home host:/x", "tree a/b host:/x", "tree .a host:/x", "tree a file:x", "tree a host:rel", "tree a host:/x\ntree a host:/y", "stick a file:/abs", "stick a file:../x"] {
        assert!(parse_manifest(bad).is_err(), "{bad}");
    }
    // INT-W9 (SN-9): a repository file as data (/etc/asound.conf).
    let m = parse_manifest("data /etc/asound.conf file:host/tests/sn/asound.conf\n").unwrap();
    assert_eq!(m[0].source, Source::File("host/tests/sn/asound.conf".into()));
    for bad in ["data /etc/a file:/abs", "data /etc/a file:../x"] {
        assert!(parse_manifest(bad).is_err(), "{bad}");
    }
    // UL-6: a locale made by localedef, only as data.
    let m = parse_manifest("data /usr/lib/locale/de_DE.utf8 localedef:de_DE/UTF-8\n").unwrap();
    assert_eq!(m[0].source, Source::Localedef { input: "de_DE".into(), charmap: "UTF-8".into() });
    for bad in ["initrd a localedef:de_DE/UTF-8", "data /a localedef:de_DE", "data /a localedef:/UTF-8", "data /a localedef:de/x/y", "data /a localedef:de_DE/../x"] {
        assert!(parse_manifest(bad).is_err(), "{bad}");
    }
    assert!(parse_manifest(&std::fs::read_to_string(crate::util::root().join(MANIFEST)).unwrap()).is_ok());
}

/// UL-6: the host's localedef makes de_DE.utf8 with every LC_* file glibc opens (localedef and the de_DE
/// source are glibc's; missing is a failure).
#[test]
fn localedef_makes_a_locale() {
    crate::util::need_tools("localedef_makes_a_locale", &[("localedef", "glibc")]);
    assert!(Path::new(I18N).join("locales/de_DE").is_file(), "localedef_makes_a_locale: {I18N}/locales/de_DE missing (glibc's locale sources)");
    let root = std::env::temp_dir().join(format!("ul6-localedef-{}", std::process::id()));
    let d = localedef(&root, "de_DE", "UTF-8", "/usr/lib/locale/de_DE.utf8").unwrap();
    assert!(d.ends_with("de_DE.utf8"));
    assert!(d.to_string_lossy().contains(&format!("/{}/", std::process::id())), "{}", d.display());
    for f in LOCALE_FILES {
        assert!(d.join(f).is_file(), "{f}");
    }
    assert!(localedef(&root, "xx_NOPE", "UTF-8", "/usr/lib/locale/xx").is_err());
    let _ = std::fs::remove_dir_all(&root);
}

/// UL-6 fixer: only locale files become links; equal data files elsewhere stay regular files.
#[test]
fn only_locale_files_are_linked() {
    let mut seen = BTreeMap::new();
    assert_eq!(link_to(&mut seen, "/usr/lib/locale/C.utf8/LC_CTYPE", "a".into()), None);
    assert_eq!(link_to(&mut seen, "/usr/lib/locale/en_US.utf8/LC_CTYPE", "a".into()).as_deref(), Some("/usr/lib/locale/C.utf8/LC_CTYPE"));
    assert_eq!(link_to(&mut seen, "/usr/share/alsa/pcm/a.conf", "b".into()), None);
    assert_eq!(link_to(&mut seen, "/usr/share/alsa/pcm/b.conf", "b".into()), None);
    assert_eq!(link_to(&mut seen, "/usr/share/zoneinfo/x", "a".into()), None);
}

#[test]
fn stick_summary_counts_trees() {
    let s = stick_summary(&[
        StickFile::new(StickKind::Prog, "BITSOS2/bin/ninja", "/nonexistent/ninja"),
        StickFile::new(StickKind::File, "BITSOS2/brave/a", "/nonexistent/a"),
        StickFile::new(StickKind::Lib, "BITSOS2/brave/lib/b.so.1", "/nonexistent/b"),
    ]);
    assert_eq!(s, ["/boot/BITSOS2/bin/ninja <- /nonexistent/ninja", "/boot/BITSOS2/brave/ (2 files, 0 MB)"]);
    assert!(!is_tree_file("BITSOS2/bin/ninja") && is_tree_file("BITSOS2/brave/brave") && is_tree_file("BITSOS2/binx/a"));
}

/// LO-1: a package without a licence folder takes the repository's folder of that name; SPDX texts never come from
/// the repository. A fake repository root and package names, so the host's own folders do not matter.
#[test]
fn licences_the_host_lacks_come_from_the_repository() {
    let root = std::env::temp_dir().join(format!("xt-lic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(LICENCES).join("bitsos-lo1-fake")).unwrap();
    std::fs::create_dir_all(root.join(LICENCES).join("spdx")).unwrap();
    std::fs::write(root.join(LICENCES).join("bitsos-lo1-fake/NOTICE.txt"), "fake").unwrap();
    std::fs::write(root.join(LICENCES).join("spdx/BitsOS-LO1-Fake.txt"), "fake").unwrap();
    let o = Origin { package: "bitsos-lo1-fake".into(), version: "1".into(), licenses: vec!["GPL".into(), "MIT".into()] };
    let (mut into, mut missing) = (BTreeMap::new(), BTreeSet::new());
    licence_texts(&root, &o, &mut into, &mut missing).unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    assert_eq!(into.get("usr/share/licenses/bitsos-lo1-fake/NOTICE.txt").map(Vec::as_slice), Some(&b"fake"[..]));
    let o = Origin { package: "bitsos-lo1-none".into(), version: "1".into(), licenses: vec!["BitsOS-LO1-Fake".into()] };
    let (mut into, mut missing) = (BTreeMap::new(), BTreeSet::new());
    licence_texts(&root, &o, &mut into, &mut missing).unwrap();
    assert!(into.is_empty(), "an SPDX text from the repository: {:?}", into.keys());
    assert_eq!(missing.into_iter().collect::<Vec<_>>(), ["bitsos-lo1-none (BitsOS-LO1-Fake)"]);
    let _ = std::fs::remove_dir_all(&root);
    // The repository's own folders, for the packages LibreOffice's libraries bring.
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(LICENCES);
    for f in ["e2fsprogs/com_err-SIPB.txt", "e2fsprogs/README.txt", "libassuan/FSFULLR.txt"] {
        assert!(repo.join(f).is_file(), "{f}");
    }
    assert!(!repo.join("spdx").exists(), "no general SPDX fallback in the repository");
}

/// BR-2: libidn2's pacman licences `GPL2  LGPL3` find their SPDX texts.
#[test]
fn legacy_licence_names() {
    assert_eq!((legacy_spdx("GPL2"), legacy_spdx("LGPL3"), legacy_spdx("MPL2")), ("GPL-2.0-only", "LGPL-3.0-only", "MPL-2.0"));
    assert_eq!(legacy_spdx("MIT"), "MIT");
    let o = Origin { package: "-".into(), version: "-".into(), licenses: vec!["GPL2  LGPL3".into()] };
    let (mut into, mut missing) = (BTreeMap::new(), BTreeSet::new());
    licence_texts(Path::new("."), &o, &mut into, &mut missing).unwrap();
    if Path::new("/usr/share/licenses/spdx/GPL-2.0-only.txt").exists() {
        assert!(missing.is_empty() && into.contains_key("usr/share/licenses/spdx/GPL-2.0-only.txt"), "{missing:?}");
    }
}

#[test]
fn libset_parses() {
    let s = parse_libset(&std::fs::read_to_string(crate::util::root().join(LIBSET)).unwrap()).unwrap();
    assert!(s.contains(&("ld-linux-x86-64.so.2".into(), When::Always)) && s.contains(&("libstdc++.so.6".into(), When::Always)));
    assert!(parse_libset("libc.so.6 maybe").is_err() && parse_libset("ls always").is_err());
}

#[test]
fn library_places() {
    assert_eq!(lib_dest("ld-linux-x86-64.so.2").as_deref(), Some("usr/lib/ld-linux-x86-64.so.2"));
    assert_eq!(lib_dest("libstdc++.so.6").as_deref(), Some("usr/lib/libstdc++.so.6"));
    assert_eq!(lib_dest("ninja"), None);
}

#[test]
fn dynamic_is_pt_interp() {
    assert!(!is_dynamic(b"\x7fELF"));
    assert!(is_dynamic(&std::fs::read("/usr/bin/ls").expect("the build host is a glibc Linux with coreutils (this test cannot run without it)")));
    let loader = std::fs::read("/usr/lib/ld-linux-x86-64.so.2").expect("the build host is a glibc Linux with coreutils (this test cannot run without it)");
    assert!(!is_dynamic(&loader), "the loader has no PT_INTERP");
}

#[test]
fn drift_is_by_path() {
    let lock = vec!["lib /usr/lib/libc.so.6 10 aa glibc 1 X".to_string(), "lib /usr/lib/libm.so.6 5 bb glibc 1 X".to_string()];
    assert!(lock_drift(&lock, &lock).is_empty());
    let now = vec!["lib /usr/lib/libc.so.6 11 ab glibc 2 X".to_string(), "lib /usr/lib/libz.so.1 1 cc zlib 1 Z".to_string()];
    let d = lock_drift(&lock, &now);
    assert_eq!(d.len(), 2);
    assert!(d[0].starts_with("changed: ") && d[0].ends_with("(lock: glibc 1)") && d[1].starts_with("not in the lock: "), "{d:?}");
}

/// The CachyOS oracle of ktest ul.pkg.cxx: the program built as the image builds it prints pkg-cxx.out.
#[test]
fn pkg_cxx_on_the_host() {
    crate::util::need_tools("pkg_cxx_on_the_host", &[("g++", "gcc")]);
    let root = crate::util::root();
    let out = std::env::temp_dir().join(format!("xt-pkg-{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    let it = Item { place: Place::Initrd, name: "pkg-cxx".into(), source: Source::Gxx("user/packaging/tests/pkg-cxx.cc".into()) };
    let exe = compile(&root, &it, &out).unwrap();
    let o = Command::new(&exe).output().unwrap();
    assert!(o.status.success());
    assert_eq!(String::from_utf8_lossy(&o.stdout), std::fs::read_to_string(root.join("user/packaging/tests/pkg-cxx.out")).unwrap());
    let names: Vec<String> = ldd(&exe).unwrap().into_iter().map(|(n, _)| n).collect();
    for n in ["libstdc++.so.6", "libm.so.6", "libgcc_s.so.1", "libc.so.6", "ld-linux-x86-64.so.2"] {
        assert!(names.iter().any(|x| x == n), "{n} not in {names:?}");
    }
    let _ = std::fs::remove_dir_all(&out);
}

//! Host tests of image.rs.
use super::*;
use package::{StickFile, StickKind};

#[test]
fn a_lean_image_with_bitsrun_needs_bwrap() {
    let p = |names: &[&str]| names.iter().map(|n| (n.to_string(), PathBuf::from(n))).collect::<Vec<_>>();
    assert!(bwrap_beside_bitsrun(&p(&["bitsrun", "bwrap"]), true, false).is_ok());
    assert!(bwrap_beside_bitsrun(&p(&["init"]), true, false).is_ok(), "no bitsrun, nothing to ask");
    assert!(bwrap_beside_bitsrun(&p(&["bitsrun"]), true, false).unwrap_err().contains("bwrap"));
    assert!(bwrap_beside_bitsrun(&p(&["bitsrun"]), true, true).is_ok(), "V2_PKG_OPTIONAL: a note");
    assert!(bwrap_beside_bitsrun(&p(&["bitsrun"]), false, false).is_ok(), "a test image: a note");
}

#[test]
fn only_built_executables_go_into_the_image() {
    let j = concat!(
        r#"{"reason":"compiler-artifact","target":{"name":"usys"},"executable":null}"#, "\n",
        r#"{"reason":"compiler-artifact","target":{"name":"init"},"executable":"/t/release/init","fresh":true}"#, "\n",
        r#"{"reason":"build-script-executed","package_id":"x"}"#, "\n",
        r#"{"reason":"compiler-artifact","executable":"/t/release/odd\\"name"}"#, "\n",
        r#"{"reason":"build-finished","success":true}"#,
    );
    assert_eq!(built_executables(j), [PathBuf::from("/t/release/init")]);
}

#[test]
fn config_has_defaults_then_extras() {
    let c = config_text(&["ktest=mm".into(), "x=1".into()]);
    assert!(c.contains("loglevel=info") && c.contains("panic=halt"));
    assert!(c.trim_end().ends_with("ktest=mm\nx=1"));
}

#[test]
fn image_grows_with_its_files() {
    assert_eq!(image_kib(0), 65536);
    assert_eq!(image_kib(10 << 20), 65536);
    let k = image_kib(80 << 20);
    assert!(k >= 116 * 1024 && k % 1024 == 0, "{k}");
}

/// A requested data.img gets its room and the 512 MiB V2 keeps free; none asked, or turned off, adds nothing.
#[test]
fn a_requested_data_image_gets_its_room() {
    let c = |v: &[&str]| data_room_kib(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(c(&["token=x"]), Ok(0));
    assert_eq!(c(&["data_img_mb=0"]), Ok(0));
    assert_eq!(c(&["data_img_mb=1", "data_img_mb=256"]), Ok((256 + 512 + 64) * 1024));
    assert!(c(&["data_img_mb=lots"]).unwrap_err().contains("no number"));
}

#[test]
fn names_are_checked() {
    assert!(safe_name("ktest-1_a").is_ok());
    assert!(safe_name("../x").is_err());
    assert!(safe_name("").is_err());
}

#[test]
fn stick_id_is_32_hex() {
    assert_eq!(TEST_STICK_ID.len(), 32);
    assert!(TEST_STICK_ID.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn image_has_the_stick_layout() {
    crate::util::need_tools("image_has_the_stick_layout", &[("mkfs.fat", "dosfstools"), ("mcopy", "mtools"), ("mdir", "mtools")]);
    let root = std::env::temp_dir().join(format!("xt-image-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("k"), b"KERNEL-BYTES").unwrap();
    std::fs::write(root.join("b.efi"), b"MZ").unwrap();
    std::fs::write(root.join("prog"), b"\x7fELFxx").unwrap();
    let art = Artefacts { kernel: root.join("k"), bitsboot: root.join("b.efi"), programs: vec![("prog".into(), root.join("prog"))], stick: vec![StickFile::new(StickKind::Prog, "BITSOS2/bin/big", root.join("prog")), StickFile::new(StickKind::File, "BITSOS2/tree/app/x", root.join("prog"))] };
    let o = ImageOpts { name: "t1".into(), generation: 3, config_extra: vec!["ktest=mm".into()], build: BuildOpts::default(), test_pairing: false };
    let img = make_image_from(&root, &o, &art).unwrap();
    let ls = |dir: &str| {
        let out = Command::new("mdir").args(["-b", "-i"]).arg(&img).arg(dir).output().unwrap();
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let sys = ls("::/BITSOS2/SYS/3");
    assert!(sys.contains("KERNEL") && sys.contains("INITRD"), "{sys}");
    assert!(ls("::/EFI/BOOT").contains("BOOTX64.EFI"));
    assert!(ls("::/BITSOS2/bin").contains("big"));
    let top = ls("::/BITSOS2");
    assert!(top.contains("CONFIG.TXT") && top.contains("STICK.ID"), "{top}");
    let cfg = Command::new("mtype").arg("-i").arg(&img).arg("::/BITSOS2/CONFIG.TXT").output().unwrap();
    assert!(String::from_utf8_lossy(&cfg.stdout).contains("ktest=mm"));
    // Georg 30.10.: no tree without V2_STICK_TREES, a ktest image included.
    assert!(!top.contains("tree"), "{top}");
    let o = ImageOpts { name: "t2".into(), generation: 1, config_extra: vec![], build: BuildOpts { release: false, ktest: true }, test_pairing: false };
    let img = make_image_from(&root, &o, &art).unwrap();
    let out = Command::new("mdir").args(["-b", "-i"]).arg(&img).arg("::/BITSOS2").output().unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).to_lowercase().contains("tree"), "{}", String::from_utf8_lossy(&out.stdout));
    let _ = std::fs::remove_dir_all(&root);
}

/// The initramfs's package.txt lists the image's own stick files: a stick list an earlier build left in the tree
/// (target/xtask/pkg/stick.list, here naming a file that went, as the prebuilt one named Cobalt's) decides nothing.
/// Without this an image of no stick files failed on the leftover list (test_pairing's test in every lane worktree).
#[test]
fn package_txt_lists_the_images_own_stick_files() {
    crate::util::need_tools("package_txt_lists_the_images_own_stick_files", &[("mkfs.fat", "dosfstools"), ("mcopy", "mtools")]);
    let root = std::env::temp_dir().join(format!("xt-image-own-stick-{}", std::process::id()));
    crate::util::unstick(&root);
    std::fs::create_dir_all(xdir(&root).join("pkg")).unwrap();
    std::fs::write(xdir(&root).join("pkg/stick.list"), format!("file\tBITSOS2/gone/x\t{}\n", root.join("gone").display())).unwrap();
    for (f, b) in [("k", &b"KERNEL-BYTES"[..]), ("b.efi", b"MZ"), ("prog", b"\x7fELFxx")] {
        std::fs::write(root.join(f), b).unwrap();
    }
    let mut art = Artefacts { kernel: root.join("k"), bitsboot: root.join("b.efi"), programs: vec![("prog".into(), root.join("prog"))], stick: vec![] };
    let o = ImageOpts { name: "own".into(), generation: 1, config_extra: vec![], build: BuildOpts::default(), test_pairing: false };
    let stick_lines = |art: &Artefacts| {
        make_image_from(&root, &o, art).unwrap();
        let initrd = std::fs::read(xdir(&root).join("esp-own/BITSOS2/SYS/1/INITRD")).unwrap();
        let e = cpio::read(&initrd).unwrap();
        let list = e.iter().find(|e| e.name == package::LIST).expect("package.txt");
        String::from_utf8_lossy(&list.data).lines().filter(|l| l.starts_with("stick ")).map(String::from).collect::<Vec<_>>()
    };
    assert_eq!(stick_lines(&art), Vec::<String>::new(), "no stick files, none listed");
    art.stick = vec![StickFile::new(StickKind::Prog, "BITSOS2/bin/big", root.join("prog"))];
    let lines = stick_lines(&art);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("stick /boot/BITSOS2/bin/big 6 "), "{lines:?}");
    crate::util::unstick(&root);
}

/// Georg 30.10.: a tree goes only into an image V2_STICK_TREES names, never by a ktest filter.
#[test]
fn trees_only_with_v2_stick_trees() {
    let f = "BITSOS2/brave/lib/libgtk-3.so.0";
    assert!(!tree_wanted(f, None), "no ktest or scenario image carries a tree by itself");
    let d = std::env::temp_dir().join(format!("xt-treelist-{}", std::process::id()));
    std::fs::create_dir_all(d.join("BITSOS2/brave/lib")).unwrap();
    std::fs::write(d.join("BITSOS2/brave/lib/a.so"), b"abc").unwrap();
    tree_lists(&d, ["BITSOS2/brave/lib/a.so"].into_iter()).unwrap();
    let l = std::fs::read_to_string(d.join("BITSOS2/brave/PKGLIST.TXT")).unwrap();
    assert_eq!(l, "stick /boot/BITSOS2/brave/lib/a.so 3 ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n");
    let _ = std::fs::remove_dir_all(&d);
    assert!(tree_wanted(f, Some("1")) && tree_wanted(f, Some("mesa, Brave")));
    assert!(!tree_wanted(f, Some("mesa")) && !tree_wanted(f, Some("")));
    assert!(tree_wanted("BITSOS2/libreoffice/program/soffice.bin", Some("libreoffice")));
}

/// EINS-D: with bits in the image every command of the scripting set is a link to it, unless a program of
/// that name is there itself.
#[test]
fn the_scripting_commands_link_to_bits() {
    let root = std::env::temp_dir().join(format!("xt-bits-{}", std::process::id()));
    std::fs::create_dir_all(root.join("user/tools/bits")).unwrap();
    std::fs::write(root.join("user/tools/bits/skripte.txt"), "# set\npython python3 python\njq jq # json\n").unwrap();
    let mut programs = Vec::new();
    for n in ["bits", "jq"] {
        std::fs::write(root.join(n), b"\x7fELF").unwrap();
        programs.push((n.to_string(), root.join(n)));
    }
    let e = initrd_entries(&root, &programs, &[]).unwrap();
    let link = |n: &str| e.iter().find(|x| x.name == n).map(|x| (x.mode & 0o170000 == 0o120000, x.data.clone()));
    assert_eq!(link("bin/python3"), Some((true, b"bits".to_vec())));
    assert_eq!(link("bin/python"), Some((true, b"bits".to_vec())));
    assert_eq!(link("bin/jq").map(|l| l.0), Some(false), "a real jq wins");
    assert!(link("bin/set").is_none() && link("bin/json").is_none(), "comments are no commands");
    let _ = std::fs::remove_dir_all(&root);
}

/// UL-5: the same inputs give the same initramfs bytes, the package list is sorted by path and complete
/// (every program and library with its SHA-256), and the libraries sit in usr/lib behind CachyOS's links.
#[test]
fn package_is_reproducible() {
    let root = std::env::temp_dir().join(format!("xt-repro-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut programs = Vec::new();
    for (n, body) in [("hello", &b"\x7fELF hello"[..]), ("ld-linux-x86-64.so.2", b"loader"), ("libc.so.6", b"libc")] {
        std::fs::write(root.join(n), body).unwrap();
        programs.push((n.to_string(), root.join(n)));
    }
    let one = crate::cpio::write(&initrd_entries(&root, &programs, &[]).unwrap());
    let two = crate::cpio::write(&initrd_entries(&root, &programs, &[]).unwrap());
    assert!(one == two, "two builds of the same inputs differ");
    let e = crate::cpio::read(&one).unwrap();
    let get = |n: &str| e.iter().find(|x| x.name == n).unwrap_or_else(|| panic!("no {n}"));
    assert_eq!(get("lib64").data, b"usr/lib");
    assert_eq!(get("lib").data, b"usr/lib");
    assert_eq!(get("usr/lib64").data, b"lib");
    assert_eq!(get("usr/lib/ld-linux-x86-64.so.2").data, b"loader");
    assert!(!e.iter().any(|x| x.name.starts_with("lib64/")));
    let list = String::from_utf8(get(package::LIST).data.clone()).unwrap();
    let paths: Vec<&str> = list.lines().filter(|l| !l.starts_with('#') && !l.starts_with("mode")).filter_map(|l| l.split_whitespace().nth(1)).collect();
    let mut sorted = paths.clone();
    sorted.sort();
    assert_eq!(paths, sorted);
    for (p, body) in [("/bin/hello", &b"\x7fELF hello"[..]), ("/usr/lib/libc.so.6", b"libc"), ("/usr/lib/ld-linux-x86-64.so.2", b"loader")] {
        let want = format!(" {p} {} {}", body.len(), package::sha256(body));
        assert!(list.lines().any(|l| l.contains(&want)), "{p} not listed with its hash:\n{list}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Made honest: what an image build cannot read is an error with its path, never a program, applet link or file
/// left out of the image without a word. Not there stays what it was.
#[test]
fn what_an_image_cannot_read_is_an_error() {
    use crate::util::{unreadable, unreadable_dir, unstick};
    let root = std::env::temp_dir().join(format!("xt-img-honest-{}", std::process::id()));
    unstick(&root);
    std::fs::create_dir_all(&root).unwrap();
    let prog = root.join("prog");
    std::fs::write(&prog, b"\x7fELF and more").unwrap();
    assert_eq!(is_elf(&prog), Ok(true));
    unreadable(&prog);
    assert!(is_elf(&prog).unwrap_err().contains("prog"), "an unreadable program is no \"not ELF\"");
    assert_eq!(build_c(&root), Ok(Vec::new()), "no C folders: no C programs");
    unreadable_dir(&root.join("user/c"));
    assert!(build_c(&root).unwrap_err().contains("user/c"));
    let bb = root.join("bb/busybox");
    std::fs::create_dir_all(bb.parent().unwrap()).unwrap();
    std::fs::write(&bb, "x").unwrap();
    assert!(initrd_entries(&root, &[("busybox".into(), bb.clone())], &[]).err().is_some_and(|e| e.contains("applets")), "no /bin/ls without a word");
    assert!(initrd_entries(&root, &[("bits".into(), bb)], &[]).err().is_some_and(|e| e.contains("skripte.txt")));
    let extra = root.join("extra");
    unreadable_dir(&extra);
    assert!(add_dir(&extra, &extra, &mut Vec::new()).unwrap_err().contains("extra"));
    let esp = xdir(&root).join("esp-honest");
    crate::util::stuck_dir(&esp);
    let o = ImageOpts { name: "honest".into(), generation: 1, config_extra: Vec::new(), build: BuildOpts { release: false, ktest: false }, test_pairing: false };
    let art = Artefacts { kernel: root.join("k"), bitsboot: root.join("b"), programs: Vec::new(), stick: Vec::new() };
    assert!(make_image_from(&root, &o, &art).unwrap_err().starts_with("cannot clear"), "an old file would go into the image");
    for d in [root.join("user/c"), extra] {
        std::fs::set_permissions(d, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    unstick(&esp);
    unstick(&root);
}

/// Outcome 3: a folder the size count cannot read counts 0, as always, and says so; the others still count.
#[test]
fn an_unreadable_folder_counts_nothing_and_is_reported() {
    let root = std::env::temp_dir().join(format!("xt-img-bytes-{}", std::process::id()));
    crate::util::unstick(&root);
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::write(root.join("a/f"), [0u8; 100]).unwrap();
    std::fs::write(root.join("g"), [0u8; 20]).unwrap();
    assert_eq!(dir_bytes(&root), 120);
    crate::util::unreadable_dir(&root.join("shut"));
    crate::util::take_warnings();
    assert_eq!(dir_bytes(&root), 120);
    assert!(crate::util::take_warnings().iter().any(|w| w.contains("cannot list") && w.contains("shut")));
    std::fs::set_permissions(root.join("shut"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    crate::util::unstick(&root);
}

/// A temporary tree for real initramfs builds through the cache: three programs and a "kernel" nm can read.
fn cached_root(name: &str) -> (PathBuf, Vec<(String, PathBuf)>, PathBuf) {
    crate::util::need_tools(name, &[("nm", "binutils")]);
    let root = std::env::temp_dir().join(format!("xt-{name}-{}", std::process::id()));
    crate::util::unstick(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut programs = Vec::new();
    for (n, body) in [("hello", &b"\x7fELF hello"[..]), ("ld-linux-x86-64.so.2", b"loader"), ("libc.so.6", b"libc")] {
        std::fs::write(root.join(n), body).unwrap();
        programs.push((n.to_string(), root.join(n)));
    }
    let kernel = root.join("kernel");
    std::fs::copy("/usr/lib/crt1.o", &kernel).expect("glibc's crt1.o, an object with code symbols");
    (root, programs, kernel)
}

fn kept(root: &Path) -> usize {
    std::fs::read_dir(cache::dir(root)).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "cpio")).count()
}

/// Wave 59: the same inputs give the kept bytes, which are those of a build without the cache; one changed input
/// (a program's byte, the kernel, a manifest line, its file, a file of initrd-extra) gives a new initramfs.
#[test]
fn the_initramfs_is_kept_by_the_content_of_its_inputs() {
    let (root, programs, kernel) = cached_root("initrd-cache");
    let one = initrd_bytes_for(&root, &programs, &[], &kernel).unwrap();
    let mut fresh = initrd_entries(&root, &programs, &[]).unwrap();
    fresh.extend(kernel_syms(&kernel));
    assert!(one == crate::cpio::write(&fresh), "the kept bytes are not those of a build without the cache");
    assert!(crate::cpio::read(&one).unwrap().iter().any(|e| e.name == "boot/kernel.syms" && e.data.windows(6).any(|w| w == b"_start")));
    assert_eq!(kept(&root), 1);
    assert!(initrd_bytes_for(&root, &programs, &[], &kernel).unwrap() == one);
    assert_eq!(kept(&root), 1, "the same inputs are a hit");
    let mut seen = vec![one];
    let changed = |what: &str, seen: &mut Vec<Vec<u8>>| {
        let b = initrd_bytes_for(&root, &programs, &[], &kernel).unwrap();
        assert!(!seen.contains(&b), "{what}: no new initramfs");
        seen.push(b);
        assert_eq!(kept(&root), seen.len(), "{what}: no new key");
    };
    std::fs::write(&programs[0].1, b"\x7fELF hellp").unwrap();
    changed("one byte of a program", &mut seen);
    std::fs::copy("/usr/lib/crti.o", &kernel).unwrap();
    changed("another kernel", &mut seen);
    std::fs::create_dir_all(root.join("user/packaging")).unwrap();
    std::fs::write(root.join("conf"), "a=1\n").unwrap();
    std::fs::write(root.join(package::MANIFEST), "data /etc/bitsos-cache-test.conf file:conf\n").unwrap();
    changed("a manifest line", &mut seen);
    std::fs::write(root.join("conf"), "a=2\n").unwrap();
    changed("the file of a manifest line", &mut seen);
    let e = crate::cpio::read(seen.last().unwrap()).unwrap();
    assert!(e.iter().any(|e| e.name == "etc/bitsos-cache-test.conf" && e.data == b"a=2\n"));
    std::fs::create_dir_all(root.join("host/xtask/initrd-extra/etc")).unwrap();
    std::fs::write(root.join("host/xtask/initrd-extra/etc/x"), "x").unwrap();
    changed("a file of initrd-extra", &mut seen);
    crate::util::unstick(&root);
}

/// The library set's drift from the lock is a note of the build, kept with the initramfs for every hit.
#[test]
fn a_kept_initramfs_keeps_its_notes() {
    let (root, programs, kernel) = cached_root("initrd-notes");
    initrd_bytes_for(&root, &programs, &[], &kernel).unwrap();
    let meta = std::fs::read_dir(cache::dir(&root)).unwrap().map(|e| e.unwrap().path()).find(|p| p.extension().is_some_and(|x| x == "meta")).unwrap();
    let text = std::fs::read_to_string(meta).unwrap();
    assert!(text.contains("note the glibc library set differs from") && text.contains("not in the lock: lib /usr/lib/libc.so.6 4 "), "{text}");
    crate::util::unstick(&root);
}

/// A package version is an input of the key, and so is the list of stick files with each file.
#[test]
fn package_versions_and_stick_files_are_inputs() {
    let (root, programs, _) = cached_root("initrd-versions");
    let key = |installed: &str, stick: &[StickFile]| {
        let mut k = cache::Inputs::default();
        package::key_inputs(&root, &programs, stick, Some(installed), &mut k).unwrap();
        k.key().hex
    };
    let first = key("glibc 2.44-1\nzlib 1.3-1\n", &[]);
    assert_eq!(key("glibc 2.44-1\nzlib 1.3-1\n", &[]), first);
    assert_ne!(key("glibc 2.44-2\nzlib 1.3-1\n", &[]), first, "a version");
    std::fs::write(root.join("s"), "tree file").unwrap();
    let list = [StickFile::new(StickKind::File, "BITSOS2/t/s", root.join("s"))];
    let with = key("glibc 2.44-1\nzlib 1.3-1\n", &list);
    assert_ne!(with, first, "a stick file");
    std::fs::write(root.join("s"), "tree filf").unwrap();
    assert_ne!(key("glibc 2.44-1\nzlib 1.3-1\n", &list), with, "a stick file's bytes");
    crate::util::unstick(&root);
}

/// CONFIG.TXT and the generation are the ESP's, not the initramfs's: two images of other settings share one key.
#[test]
fn config_and_generation_keep_the_initramfs() {
    crate::util::need_tools("config_and_generation_keep_the_initramfs", &[("mkfs.fat", "dosfstools"), ("mcopy", "mtools")]);
    let (root, programs, kernel) = cached_root("initrd-config");
    std::fs::write(root.join("b.efi"), b"MZ").unwrap();
    let art = Artefacts { kernel, bitsboot: root.join("b.efi"), programs, stick: Vec::new() };
    let a = ImageOpts { name: "ca".into(), generation: 1, config_extra: vec!["ktest=mm".into()], build: BuildOpts::default(), test_pairing: false };
    let b = ImageOpts { name: "cb".into(), generation: 4, config_extra: vec!["loglevel=debug".into()], build: BuildOpts { release: false, ktest: true }, test_pairing: false };
    make_image_from(&root, &a, &art).unwrap();
    make_image_from(&root, &b, &art).unwrap();
    let x = xdir(&root);
    let initrd = |esp: &str, g: u32| std::fs::read(x.join(format!("{esp}/BITSOS2/SYS/{g}/INITRD"))).unwrap();
    assert!(initrd("esp-ca", 1) == initrd("esp-cb", 4));
    assert_eq!(kept(&root), 1);
    assert_ne!(std::fs::read(x.join("esp-ca/BITSOS2/CONFIG.TXT")).unwrap(), std::fs::read(x.join("esp-cb/BITSOS2/CONFIG.TXT")).unwrap());
    crate::util::unstick(&root);
}

/// The image gives /bin/sudo and /bin/passwd mode 4755 (set-uid root) and other programs no set-id bit.
#[test]
fn sudo_and_passwd_are_set_uid_root() {
    assert_eq!(program_perm("sudo"), 0o4755);
    assert_eq!(program_perm("passwd"), 0o4755);
    assert_eq!(program_perm("busybox"), 0o755);
    assert_eq!(program_perm("bitsinstall"), 0o755);
}

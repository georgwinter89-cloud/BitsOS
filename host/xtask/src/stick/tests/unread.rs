//! A stick that cannot be read where the tool decides what to keep, delete or write (the PIN, the folders it looks
//! up): nothing is planned, nothing changes, and the refusal names the path. What is not there is still nothing there.
use super::*;

/// `rel` on the stick becomes a link to itself (its type and contents cannot be read: ELOOP, as root too); the run
/// `args` is refused naming `why`, and once the link is gone the stick is what it was.
fn refused_with_loop(e: &Env, rel: &str, args: &[&str], why: &str) {
    let before = e.snap();
    let p = e.stick.join(rel);
    std::os::unix::fs::symlink(&p, &p).unwrap();
    let r = e.run(args, "J");
    std::fs::remove_file(&p).unwrap();
    refused(e, r, &before, why);
}

fn with_generation(e: &Env) {
    e.v2();
    e.put("BITSOS2/SYS/1/KERNEL", &fake_kernel(b"k1"));
    e.put("BITSOS2/SYS/1/INITRD", &fake_initrd(b""));
    e.put("BITSOS2/SYS/1/OK", b"");
}

#[test]
fn a_pin_that_cannot_be_read_stops_before_any_plan() {
    let e = env("unread-pin");
    with_generation(&e);
    let b = e.bundle("b", "k2", "old");
    for args in [&["--prune", "--write"][..], &["--prune"], &["--bundle", &b, "--write"], &["--unpin", "--write"]] {
        refused_with_loop(&e, "BITSOS2/SYS/PIN", args, "the PIN cannot be read");
    }
    // A link to a folder, or a PIN too large to hold a number, names no generation: invalid, as bitsboot takes it.
    std::os::unix::fs::symlink(e.stick.join("BITSOS2/SYS/1"), e.stick.join("BITSOS2/SYS/PIN")).unwrap();
    assert_eq!(sys::scan(&e.stick).unwrap().pin, sys::Pin::Invalid);
    std::fs::remove_file(e.stick.join("BITSOS2/SYS/PIN")).unwrap();
    e.put("BITSOS2/SYS/PIN", &[b'1'; 5000]);
    assert_eq!(sys::scan(&e.stick).unwrap().pin, sys::Pin::Invalid);
}

#[test]
fn a_folder_that_cannot_be_listed_is_never_planned_on() {
    // \EFI cannot be listed (a file): no loader is planned into it.
    let e = env("unread-efi");
    with_generation(&e);
    let b = e.bundle("b", "k2", "new");
    std::fs::remove_dir_all(e.stick.join("EFI")).unwrap();
    e.put("EFI", b"not a folder");
    let s = e.snap();
    refused(&e, e.run(&["--bundle", &b, "--write"], "J"), &s, "EFI cannot be read");
    // \BITSOS2 cannot be listed: the identity there is not read as missing (V1's would be taken instead).
    let e = env("unread-b2");
    e.v1();
    e.put("BITSOS2", b"not a folder");
    let bk = e.dir.join("bk").display().to_string();
    let s = e.snap();
    refused(&e, e.run(&["--retire-v1", "--backup", &bk, "--write"], "J"), &s, "BITSOS2 cannot be read");
    assert!(!e.dir.join("bk").exists(), "no backup was started");
    // A Windows entry whose type cannot be read is not taken for no Windows folder.
    let e = env("unread-win");
    with_generation(&e);
    refused_with_loop(&e, "Windows", &["--prune", "--write"], "Windows cannot be read");
}

#[test]
fn what_is_not_there_is_nothing_there() {
    let e = env("absent");
    e.v2();
    assert_eq!(sys::scan(&e.stick).unwrap(), sys::SysState { bitsos2: Some("BITSOS2".into()), ..Default::default() });
    std::fs::create_dir(e.stick.join("BITSOS2/SYS")).unwrap();
    assert_eq!(sys::scan(&e.stick).unwrap().pin, sys::Pin::None);
    let b = e.bundle("b", "k1", "new");
    e.run(&["--bundle", &b, "--write"], "J").unwrap();
    assert_eq!(e.gens(), vec![1]);
    assert_eq!(gate::find_ci(&e.stick, "nothing"), Ok(None));
    assert_eq!(gate::resolve_ci(&e.stick, "efi/boot/bootx64.efi"), Ok(Some(e.stick.join("EFI/BOOT/BOOTX64.EFI"))));
    assert_eq!(gate::resolve_ci(&e.stick, "EFI/NOTHING/X"), Ok(None));
    assert_eq!(gate::find_ci(&e.stick.join("nothing"), "x"), Ok(None), "a folder that is not there has no entries");
    let err = gate::resolve_ci(&e.stick, "EFI/BOOT/BOOTX64.EFI/X").unwrap_err();
    assert!(err.contains("BOOTX64.EFI cannot be read"), "{err}");
}

/// The stick as `identify` sees it, with the recorded ID.
fn identify(e: &Env) -> Result<Ident, String> {
    gate::identify(&e.fake, &e.stick, gate::parse_id(ID.as_bytes()), false)
}

/// `rel` (a folder) gives way to `with`, `f` runs, and the folder comes back.
fn instead_of(e: &Env, rel: &str, with: impl FnOnce(&Path), f: impl FnOnce()) {
    let (p, aside) = (e.stick.join(rel), e.dir.join("aside"));
    std::fs::rename(&p, &aside).unwrap();
    with(&p);
    f();
    if p.is_dir() {
        std::fs::remove_dir(&p).unwrap();
    } else {
        std::fs::remove_file(&p).unwrap();
    }
    std::fs::rename(&aside, &p).unwrap();
}

fn self_link(p: &Path) {
    std::os::unix::fs::symlink(p, p).unwrap();
}

fn a_file(p: &Path) {
    std::fs::write(p, b"not a folder").unwrap();
}

/// Each folder `identify` looks into before it judges the stick: one that cannot be listed, or whose type cannot be
/// read, refuses it, naming the folder; the same folder not there is no V1 and no loader.
#[test]
fn identify_refuses_a_folder_it_cannot_read() {
    let e = env("unread-ident");
    e.v2();
    let id = identify(&e).unwrap();
    assert!(!id.v1_dir && id.loader == Loader::V2, "nothing of V1, the V2 loader");
    let refused = |why: &str| {
        let r = identify(&e).err().unwrap_or_else(|| panic!("not refused: {why}"));
        assert!(r.starts_with("refused: ") && r.contains(&format!("{why} cannot be read")) && r.ends_with("Nothing was written."), "{why}: {r}");
    };
    instead_of(&e, "EFI", a_file, || refused("EFI"));
    instead_of(&e, "EFI", self_link, || refused("EFI"));
    for with in [a_file, self_link] {
        std::fs::create_dir(e.stick.join("BITSOS")).unwrap();
        instead_of(&e, "BITSOS", with, || refused("BITSOS"));
        std::fs::remove_dir(e.stick.join("BITSOS")).unwrap();
    }
    self_link(&e.stick.join("Windows"));
    refused("Windows");
    std::fs::remove_file(e.stick.join("Windows")).unwrap();
    std::fs::remove_dir_all(e.stick.join("EFI")).unwrap();
    assert_eq!(identify(&e).unwrap().loader, Loader::None, "no EFI folder: no loader");
}

/// `remove_v1` looks everything up again before its first change: a \BITSOS2 that cannot be listed, or a \BITSOS
/// whose type cannot be read, leaves V1 and the rest of the stick whole.
#[test]
fn remove_v1_changes_nothing_when_a_look_up_fails() {
    let e = env("unread-remove");
    e.v1();
    let id = identify(&e).unwrap();
    let plan = retire::plan(&id, &e.dir.join("bk"), |_| Ok(1 << 34)).unwrap();
    let before = e.snap();
    let stays = |why: &str| {
        let r = retire::remove_v1(&id, &plan).unwrap_err();
        assert!(r.contains(&format!("{why} cannot be read")) && r.ends_with("V1 stays"), "{why}: {r}");
    };
    for with in [a_file, self_link] {
        with(&e.stick.join("BITSOS2"));
        stays("BITSOS2");
        std::fs::remove_file(e.stick.join("BITSOS2")).unwrap();
        assert_eq!(e.snap(), before, "BITSOS2");
    }
    instead_of(&e, "BITSOS", self_link, || stays("BITSOS"));
    assert_eq!(e.snap(), before, "BITSOS");
    retire::remove_v1(&id, &plan).unwrap();
    assert!(!e.has("BITSOS") && e.get("BITSOS2/STICK.ID") == format!("{ID}\r\n").as_bytes(), "the same stick, whole, retires");
}

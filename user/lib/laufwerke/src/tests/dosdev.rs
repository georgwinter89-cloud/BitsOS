use super::{dir, fat};
use crate::dosdev::{fd_path, open_dir};
use crate::{DosError, Layout, Letter, Letters, Map, TargetWhy, Volume, write_dosdevices};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

/// A prefix in `d` with drive_c, a data folder and a stick: the map C: (prefix/drive_c), D:, E:.
fn setup(name: &str) -> (PathBuf, Map) {
    let d = dir(name);
    let prefix = d.join("windows");
    fs::create_dir_all(prefix.join("drive_c")).unwrap();
    fs::create_dir_all(d.join("data")).unwrap();
    fs::create_dir_all(d.join("stick")).unwrap();
    let layout = Layout { prefix: prefix.clone(), data_root: d.join("data"), ..Layout::bitsos() };
    let mut l = Letters::default();
    l.assign(&fat(5)).unwrap();
    let stick = Volume { mount: d.join("stick"), fstype: "vfat".into(), source: "/dev/msd1".into(), id: Some(fat(5)), label: None };
    (prefix, Map::build(&layout, &l, &[stick]).map)
}

fn links(dd: &Path) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = fs::read_dir(dd)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let target = fs::read_link(e.path()).map(|t| t.display().to_string()).unwrap_or_else(|_| "(no link)".into());
            (e.file_name().into_string().unwrap(), target)
        })
        .collect();
    v.sort();
    v
}

#[test]
fn makes_the_links_and_a_second_run_changes_nothing() {
    let (prefix, map) = setup("dos-make");
    let base = prefix.parent().unwrap().to_path_buf();
    let r = write_dosdevices(&map, &prefix).unwrap();
    assert_eq!(r.made, ["c:", "d:", "e:"]);
    let dd = prefix.join("dosdevices");
    assert_eq!(links(&dd), [
        ("c:".into(), "../drive_c".into()),
        ("d:".into(), base.join("data").display().to_string()),
        ("e:".into(), base.join("stick").display().to_string()),
    ]);
    let again = write_dosdevices(&map, &prefix).unwrap();
    assert_eq!((again.made.len(), again.replaced.len(), again.removed.len()), (0, 0, 0));
    assert_eq!(again.unchanged, ["c:", "d:", "e:"]);
}

#[test]
fn replaces_a_link_removes_wines_z_and_leaves_other_names() {
    let (prefix, map) = setup("dos-replace");
    let dd = prefix.join("dosdevices");
    fs::create_dir(&dd).unwrap();
    let outside = prefix.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink("../drive_c", dd.join("c:")).unwrap();
    symlink(&outside, dd.join("d:")).unwrap();
    symlink("/", dd.join("z:")).unwrap();
    symlink("/dev/sr0", dd.join("d::")).unwrap();
    symlink("/dev/ttyS0", dd.join("com1")).unwrap();
    fs::create_dir(dd.join("y:")).unwrap();
    symlink("/somewhere", dd.join("e:.new")).unwrap();
    let mut r = write_dosdevices(&map, &prefix).unwrap();
    r.removed.sort();
    assert_eq!((r.unchanged.as_slice(), r.replaced.as_slice(), r.made.as_slice(), r.removed.as_slice()), (&["c:".to_string()][..], &["d:".to_string()][..], &["e:".to_string()][..], &["d::".to_string(), "z:".to_string()][..]));
    assert_eq!(r.left, ["y:"]);
    let names: Vec<String> = links(&dd).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["c:", "com1", "d:", "e:", "y:"], "Wine's device guess d:: gone, other names untouched, the temp gone");
    assert_eq!(fs::read_link(dd.join("d:")).unwrap(), prefix.parent().unwrap().join("data"), "replaced, never followed");
    assert!(fs::read_dir(&outside).unwrap().next().is_none(), "nothing written where the old link pointed");
}

#[test]
fn a_dosdevices_link_out_of_the_prefix_is_refused() {
    let (prefix, map) = setup("dos-outlink");
    let outside = prefix.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, prefix.join("dosdevices")).unwrap();
    let e = write_dosdevices(&map, &prefix).unwrap_err();
    assert!(matches!(e, DosError::DosdevicesIsLink(_)), "{e:?}");
    assert!(fs::read_dir(&outside).unwrap().next().is_none(), "the outside folder stays empty");
}

#[test]
fn a_file_or_folder_under_a_drive_name_is_refused_and_nothing_changes() {
    for folder in [true, false] {
        let (prefix, map) = setup(if folder { "dos-dir" } else { "dos-file" });
        let dd = prefix.join("dosdevices");
        fs::create_dir(&dd).unwrap();
        symlink("/", dd.join("z:")).unwrap();
        if folder {
            fs::create_dir(dd.join("d:")).unwrap();
        } else {
            fs::write(dd.join("d:"), "x").unwrap();
        }
        let before = links(&dd);
        let e = write_dosdevices(&map, &prefix).unwrap_err();
        assert!(matches!(&e, DosError::NotALink(n) if n == "d:"), "{e:?}");
        assert_eq!(links(&dd), before, "no c:, z: still there: a refusal changes nothing");
        assert_eq!(dd.join("d:").is_dir(), folder, "never removed");
    }
}

#[test]
fn bad_prefixes_are_refused() {
    let (prefix, map) = setup("dos-prefix");
    let base = prefix.parent().unwrap();
    let e = |p: &Path| write_dosdevices(&map, p).unwrap_err();
    assert!(matches!(e(Path::new("windows")), DosError::Prefix(_)), "relative");
    assert!(matches!(e(&base.join("windows/../windows")), DosError::Prefix(_)), "with ..");
    symlink(&prefix, base.join("via-link")).unwrap();
    assert!(matches!(e(&base.join("via-link")), DosError::Prefix(_)), "through a symlink");
    fs::create_dir(base.join("real")).unwrap();
    symlink(base.join("real"), base.join("hop")).unwrap();
    fs::create_dir(base.join("real/inner")).unwrap();
    assert!(matches!(e(&base.join("hop/inner")), DosError::Prefix(_)), "a symlink further up");
    assert!(matches!(e(&base.join("fehlt")), DosError::Io { .. }), "a missing prefix is not made");
    fs::write(base.join("datei"), "x").unwrap();
    assert!(matches!(e(&base.join("datei")), DosError::Io { .. }), "a file as prefix");
    fs::write(prefix.join("dosdevices"), "x").unwrap();
    assert!(matches!(e(&prefix), DosError::DosdevicesNotFolder(_)));
    assert!(!base.join("fehlt").exists() && !prefix.join("via-link").exists());
    assert!(fs::read_dir(base.join("real/inner")).unwrap().next().is_none());
}

#[test]
fn the_folder_is_opened_without_following_a_link() {
    // The writer's lstat checks leave a moment in which a folder could be swapped for a link; the open itself
    // refuses the link then.
    let d = dir("dos-nofollow");
    fs::create_dir(d.join("real")).unwrap();
    symlink(d.join("real"), d.join("link")).unwrap();
    assert!(crate::dosdev::open_dir(&d.join("real")).is_ok());
    assert!(crate::dosdev::open_dir(&d.join("link")).is_err());
    fs::write(d.join("file"), "x").unwrap();
    assert!(crate::dosdev::open_dir(&d.join("file")).is_err());
}

#[test]
fn a_file_or_folder_under_a_temp_name_is_refused_and_nothing_changes() {
    for (temp, folder) in [("d:.new", false), ("c:.new", true)] {
        let (prefix, map) = setup(if folder { "dos-tempdir" } else { "dos-tempfile" });
        let dd = prefix.join("dosdevices");
        fs::create_dir(&dd).unwrap();
        symlink("/", dd.join("z:")).unwrap();
        if folder {
            fs::create_dir(dd.join(temp)).unwrap();
        } else {
            fs::write(dd.join(temp), "x").unwrap();
        }
        let before = links(&dd);
        let e = write_dosdevices(&map, &prefix).unwrap_err();
        assert!(matches!(&e, DosError::NotALink(n) if n == temp), "{e:?}");
        assert_eq!(links(&dd), before, "z: still there, no drive made: a refusal changes nothing");
        assert_eq!(dd.join(temp).is_dir(), folder, "never removed");
        assert!(dd.join(temp).exists());
    }
}

/// `base` and below it folders of 200 characters each until the path is longer than Linux takes (PATH_MAX 4096),
/// made through open folders (every single path stays short); the deepest one's path.
fn too_long_folder(base: &Path) -> PathBuf {
    let part = "x".repeat(200);
    let (mut path, mut open) = (base.to_path_buf(), open_dir(base).unwrap());
    while path.as_os_str().len() <= 4100 {
        let at = fd_path(&open).join(&part);
        fs::create_dir(&at).unwrap();
        open = open_dir(&at).unwrap();
        path.push(&part);
    }
    path
}

#[test]
fn a_write_cut_by_an_error_has_removed_z_first() {
    let d = dir("dos-cut");
    let prefix = d.join("windows");
    let dd = prefix.join("dosdevices");
    fs::create_dir_all(prefix.join("drive_c")).unwrap();
    fs::create_dir_all(d.join("data")).unwrap();
    fs::create_dir(&dd).unwrap();
    symlink("/", dd.join("z:")).unwrap();
    // A real folder whose path is longer than a link's target may be: E:'s symlink fails after the checks.
    let long = too_long_folder(&d);
    let mut l = Letters::default();
    l.assign(&fat(5)).unwrap();
    let layout = Layout { prefix: prefix.clone(), data_root: d.join("data"), ..Layout::bitsos() };
    let stick = Volume { mount: long, fstype: "vfat".into(), source: "/dev/msd1".into(), id: Some(fat(5)), label: None };
    let map = Map::build(&layout, &l, &[stick]).map;
    let e = write_dosdevices(&map, &prefix).unwrap_err();
    assert!(matches!(&e, DosError::Io { what, .. } if *what == dd.join("e:")), "{e:?}");
    assert!(fs::symlink_metadata(dd.join("z:")).is_err(), "z: was removed before the first new link");
}

/// The map C: (prefix/drive_c), D: (`data`) and E: (`stick`) in a prefix whose dosdevices holds Wine's z:.
fn with_target(name: &str, data: &Path, stick: &Path) -> (PathBuf, Map) {
    let d = dir(name);
    let prefix = d.join("windows");
    fs::create_dir_all(prefix.join("drive_c")).unwrap();
    fs::create_dir_all(prefix.join("dosdevices")).unwrap();
    symlink("/", prefix.join("dosdevices/z:")).unwrap();
    let mut l = Letters::default();
    l.assign(&fat(5)).unwrap();
    let layout = Layout { prefix: prefix.clone(), data_root: data.into(), ..Layout::bitsos() };
    let v = Volume { mount: stick.into(), fstype: "vfat".into(), source: "/dev/msd1".into(), id: Some(fat(5)), label: None };
    (prefix, Map::build(&layout, &l, &[v]).map)
}

/// The drive's folder is refused for `why`, and nothing in dosdevices changed (z: is still there).
fn refused(name: &str, data: &Path, stick: &Path, letter: char, why: fn(&TargetWhy) -> bool) {
    let (prefix, map) = with_target(name, data, stick);
    let dd = prefix.join("dosdevices");
    let before = links(&dd);
    let e = write_dosdevices(&map, &prefix).unwrap_err();
    let want = Letter::new(letter).unwrap();
    assert!(matches!(&e, DosError::Target { letter: l, why: w, .. } if *l == want && why(w)), "{name}: {e:?}");
    assert_eq!(links(&dd), before, "{name}: a refusal changes nothing");
}

#[test]
fn the_whole_linux_tree_is_never_a_drive() {
    let d = dir("dos-root-ok");
    fs::create_dir(d.join("stick")).unwrap();
    refused("dos-root-d", Path::new("/"), &d.join("stick"), 'd', |w| matches!(w, TargetWhy::WholeTree));
    let data = dir("dos-root-data");
    refused("dos-root-e", &data, Path::new("/"), 'e', |w| matches!(w, TargetWhy::WholeTree));
}

#[test]
fn the_systems_own_folders_are_never_a_drive() {
    let data = dir("dos-sys-data");
    for (i, at) in ["/proc", "/proc/self", "/sys", "/sys/block", "/dev", "/dev/shm", "/run", "/run/user", "/run/media", "/boot", "/boot/efi"].iter().enumerate() {
        refused(&format!("dos-sys-{i}"), &data, Path::new(at), 'e', |w| matches!(w, TargetWhy::System));
    }
    // Below /run/media the sticks are: not a system folder (this host has none there: the open says so).
    refused("dos-sys-media", &data, Path::new("/run/media/nobody-here/stick"), 'e', |w| matches!(w, TargetWhy::Io(_)));
}

#[test]
fn a_drive_folder_must_be_a_real_folder_reached_through_no_link() {
    let d = dir("dos-real");
    let data = d.join("data");
    fs::create_dir_all(data.join("inner")).unwrap();
    symlink(&data, d.join("datalink")).unwrap();
    fs::write(d.join("afile"), "x").unwrap();
    refused("dos-real-link", &data, &d.join("datalink"), 'e', |w| matches!(w, TargetWhy::Link));
    refused("dos-real-uplink", &data, &d.join("datalink/inner"), 'e', |w| matches!(w, TargetWhy::Link));
    refused("dos-real-dlink", &d.join("datalink"), &data, 'd', |w| matches!(w, TargetWhy::Link));
    refused("dos-real-missing", &data, &d.join("fehlt"), 'e', |w| matches!(w, TargetWhy::Io(_)));
    refused("dos-real-file", &data, &d.join("afile"), 'e', |w| matches!(w, TargetWhy::Io(_)));
    refused("dos-real-steps", &data, &d.join("data/../data"), 'e', |w| matches!(w, TargetWhy::NotPlain));
    refused("dos-real-relative", &data, Path::new("data"), 'e', |w| matches!(w, TargetWhy::NotPlain));
}

#[test]
fn a_missing_drive_c_is_refused() {
    let data = dir("dos-noc-data");
    let (prefix, map) = with_target("dos-noc", &data, &data);
    fs::remove_dir(prefix.join("drive_c")).unwrap();
    let e = write_dosdevices(&map, &prefix).unwrap_err();
    assert!(matches!(&e, DosError::Target { letter: Letter::C, why: TargetWhy::Io(_), .. }), "{e:?}");
    symlink(&data, prefix.join("drive_c")).unwrap();
    let e = write_dosdevices(&map, &prefix).unwrap_err();
    assert!(matches!(&e, DosError::Target { letter: Letter::C, why: TargetWhy::Link, .. }), "drive_c as a link: {e:?}");
    assert!(fs::symlink_metadata(prefix.join("dosdevices/z:")).is_ok(), "nothing changed");
}

#[test]
fn an_old_prefix_with_wines_own_links_ends_with_the_maps_letters() {
    // A prefix Wine made itself: its c:, z: (the whole tree), device guesses d:: and e::, com1, lpt1, a registry.
    let (prefix, map) = setup("dos-old");
    let dd = prefix.join("dosdevices");
    fs::create_dir(&dd).unwrap();
    for (name, to) in [("c:", "../drive_c"), ("z:", "/"), ("d::", "/dev/sr0"), ("e::", "/dev/sdb1"), ("com1", "/dev/ttyS0"), ("lpt1", "/dev/lp0")] {
        symlink(to, dd.join(name)).unwrap();
    }
    fs::write(dd.join("f::"), "not a link").unwrap();
    fs::write(prefix.join("system.reg"), "WINE REGISTRY Version 2\n").unwrap();
    fs::write(prefix.join("drive_c/kept.txt"), "x").unwrap();
    let mut r = write_dosdevices(&map, &prefix).unwrap();
    r.removed.sort();
    assert_eq!(r.removed, ["d::", "e::", "z:"]);
    assert_eq!(r.left, ["f::"], "a device name that is no link is left, not touched");
    let names: Vec<String> = links(&dd).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["c:", "com1", "d:", "e:", "f::", "lpt1"]);
    assert_eq!(fs::read_to_string(prefix.join("system.reg")).unwrap(), "WINE REGISTRY Version 2\n", "nothing else in the prefix touched");
    assert!(prefix.join("drive_c/kept.txt").exists());
}

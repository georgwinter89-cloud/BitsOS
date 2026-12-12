use super::{dir, fat, layout_in};
use crate::{Layout, Letter, Mount, MountsError, parse_mountinfo, read_volumes, read_volumes_in, remember, volumes, with_ids};
use std::path::PathBuf;

/// Lines as crates/vfs/src/mountinfo.rs renders BitsOS's mounts (root tmpfs, the boot stick, /data, the stick's
/// image, init's /apps bind), plus sticks with escaped names, mounts over mounts, binds of a volume (also outside
/// the system places), btrfs subvolumes (their root is not `/`) and an ntfs-3g stick (fuseblk).
const TABLE: &str = "\
1 0 0:1 / / rw,relatime - tmpfs rootfs rw
5 1 0:5 / /proc rw,nosuid,nodev,noexec,relatime - proc proc rw
6 1 0:6 / /sys rw,nosuid,nodev,noexec,relatime - sysfs sysfs rw
20 1 8:1 / /boot rw,relatime - vfat /dev/msd0p1 rw
21 1 253:0 / /data rw,relatime - ext4 /dev/mapper/data rw
22 1 7:0 / /stickdata ro,relatime - ext4 /dev/loop0 ro
23 1 253:0 /apps /apps rw,relatime shared:1 - ext4 /dev/mapper/data rw
30 1 8:17 / /media/Mein\\040Stick rw,relatime master:2 propagate_from:3 - vfat /dev/msd1p1 rw
31 1 8:33 / /media/back\\134slash\\011tab rw - exfat /dev/x\\0431 rw
32 1 8:49 / /media/over rw - vfat /dev/msd2 rw
33 1 0:41 / /media/over rw - tmpfs tmpfs rw
34 1 8:65 / /media/twice rw - vfat /dev/msd3 rw
35 1 259:1 / /media/twice rw - ext4 /dev/nvme0n1p3 rw
36 1 253:0 /Bilder /media/fotos rw - ext4 /dev/mapper/data rw
37 1 8:17 / /media/again rw - vfat /dev/msd1p1 rw
38 1 0:52 /@spiele /media/spiele rw - btrfs /dev/nvme1n1p2 rw
39 1 0:52 /@musik /media/musik rw - btrfs /dev/nvme1n1p2 rw
40 1 8:81 / /media/ntfs rw - fuseblk /dev/msd4p1 rw
";

#[test]
fn the_table_is_read_field_by_field() {
    let m = parse_mountinfo(TABLE.as_bytes()).unwrap();
    assert_eq!(m.len(), 18);
    assert_eq!(m[6], Mount { dev: (253, 0), root: "/apps".into(), point: "/apps".into(), fstype: "ext4".into(), source: "/dev/mapper/data".into() });
    assert_eq!(m[7].point, PathBuf::from("/media/Mein Stick"), "\\040 is a space; optional tags are skipped");
    assert_eq!(m[8].point, PathBuf::from("/media/back\\slash\ttab"));
    assert_eq!(m[8].source, "/dev/x#1");
}

#[test]
fn only_visible_whole_disk_volumes_outside_the_system_places() {
    let v = volumes(&parse_mountinfo(TABLE.as_bytes()).unwrap(), &Layout::bitsos());
    let got: Vec<(&str, &str)> = v.iter().map(|v| (v.mount.to_str().unwrap(), v.fstype.as_str())).collect();
    // Not /, /boot, /data, /stickdata, /apps; /media/over is hidden by the tmpfs on it; /media/twice is the ext4
    // mounted last. One place per file system: /media/fotos is a bind of /data's volume, /media/again a second
    // mount of the stick, /media/musik a second subvolume of the btrfs; /media/spiele is that btrfs's first mount
    // although its root is /@spiele.
    assert_eq!(got, [
        ("/media/Mein Stick", "vfat"),
        ("/media/back\\slash\ttab", "exfat"),
        ("/media/twice", "ext4"),
        ("/media/spiele", "btrfs"),
        ("/media/ntfs", "fuseblk"),
    ]);
    assert!(v.iter().all(|v| v.id.is_none()), "the mount table carries no ids");
}

#[test]
fn a_line_not_understood_stops_the_read() {
    let bad = |line: &str| parse_mountinfo(format!("1 0 0:1 / / rw - tmpfs rootfs rw\n{line}\n").as_bytes()).unwrap_err();
    assert_eq!(bad("2 1 8:1 / /m rw vfat /dev/a rw"), (2, "no \" - \" separator"));
    assert_eq!(bad("2 1 8:1 / /m rw - vfat /dev/a"), (2, "wrong number of fields"));
    assert_eq!(bad("2 1 8:1 / /m - vfat /dev/a rw"), (2, "wrong number of fields"));
    assert_eq!(bad("x 1 8:1 / /m rw - vfat /dev/a rw"), (2, "mount id is not a number"));
    assert_eq!(bad("2 1 8 / /m rw - vfat /dev/a rw"), (2, "device is not major:minor"));
    assert_eq!(bad("2 1 8:1 / /m\\04 rw - vfat /dev/a rw"), (2, "bad escape"));
    assert_eq!(bad("2 1 8:1 / /m\\777 rw - vfat /dev/a rw"), (2, "bad escape"));
    assert_eq!(bad("2 1 8:1 / /m\\089 rw - vfat /dev/a rw"), (2, "bad escape"), "8 and 9 are no octal digits");
    assert_eq!(bad("2 1 8:1 / /m\\18 rw - vfat /dev/a rw"), (2, "bad escape"), "two digits");
    assert_eq!(bad("2 1 8:1 / /m\\1 rw - vfat /dev/a rw"), (2, "bad escape"), "one digit");
    assert_eq!(bad("2 1 8:1:2 / /m rw - vfat /dev/a rw"), (2, "device is not major:minor"));
    assert_eq!(bad("2 1 8:1 / m rw - vfat /dev/a rw"), (2, "path is not absolute"));
    assert_eq!(bad(""), (2, "no \" - \" separator"), "an empty line inside the table");
    assert_eq!(parse_mountinfo(b"").unwrap(), [], "an empty table");
}

#[test]
fn this_hosts_own_table_reads_without_error() {
    let text = std::fs::read("/proc/self/mountinfo").unwrap();
    let m = parse_mountinfo(&text).unwrap();
    assert!(m.iter().any(|m| m.point == std::path::Path::new("/")), "{} mounts", m.len());
}

#[test]
fn the_file_is_read_and_its_errors_name_it() {
    let d = dir("mounts-file");
    let f = d.join("mountinfo");
    std::fs::write(&f, TABLE).unwrap();
    assert_eq!(read_volumes(&f, &Layout::bitsos()).unwrap().len(), 5);
    std::fs::write(&f, "1 0 0:1 / / rw - tmpfs\n").unwrap();
    let e = read_volumes(&f, &Layout::bitsos()).unwrap_err();
    assert!(matches!(e, MountsError::Line { line: 1, .. }), "{e:?}");
    assert!(e.to_string().contains(&f.display().to_string()));
    let e = read_volumes(&d.join("fehlt"), &Layout::bitsos()).unwrap_err();
    assert!(matches!(e, MountsError::Read { .. }), "a missing table is an error, not an empty one");
}

/// A fake `/sys` with the kernel's files of `dev`: `class/block/<dev>/{id,label}`.
fn sys_with(d: &std::path::Path, dev: &str, id: &str, label: &str) {
    let at = d.join("sys/class/block").join(dev);
    std::fs::create_dir_all(&at).unwrap();
    std::fs::write(at.join("id"), format!("{id}\n")).unwrap();
    std::fs::write(at.join("label"), format!("{label}\n")).unwrap();
}

/// The kernel's id and label of a FAT stick reach its volume; a volume whose device shows none (unmounted
/// meanwhile, another file system) and the other file systems keep None. A stick with an id gets E:.
#[test]
fn the_kernel_s_id_and_label_reach_the_stick() {
    let d = dir("mounts-sys");
    sys_with(&d, "msd1p1", "1A2B-3C4D", "Mein Stick");
    // The ext4 below /media/twice has files too: only FAT's id is read.
    sys_with(&d, "nvme0n1p3", "1111-2222", "x");
    // A stick without a label: an empty line.
    let t = format!("{TABLE}41 1 8:97 / /media/USB-Stick rw - vfat /dev/msd5 rw\n");
    sys_with(&d, "msd5", "0000-0001", "");
    let f = d.join("mountinfo");
    std::fs::write(&f, &t).unwrap();
    let v = read_volumes_in(&f, &d.join("sys"), &Layout::bitsos()).unwrap();
    let got: Vec<(&str, Option<crate::DriveId>, Option<&str>)> = v.iter().map(|v| (v.mount.to_str().unwrap(), v.id, v.label.as_deref())).collect();
    assert_eq!(got, [
        ("/media/Mein Stick", Some(fat(0x1a2b_3c4d)), Some("Mein Stick")),
        ("/media/back\\slash\ttab", None, None),
        ("/media/twice", None, None),
        ("/media/spiele", None, None),
        ("/media/ntfs", None, None),
        ("/media/USB-Stick", Some(fat(1)), None),
    ]);
    // The letters: each stick with an id gets its own, the first E:.
    let built = remember(&layout_in(&d), &v).unwrap();
    let e = built.map.drives().iter().find(|x| x.letter == Letter::new('E').unwrap()).expect("E:");
    assert_eq!((e.root.to_str(), e.label.as_deref()), (Some("/media/Mein Stick"), Some("Mein Stick")));
    assert!(built.map.drives().iter().any(|x| x.root.to_str() == Some("/media/USB-Stick") && x.letter.is_for_volumes()));
    // This host's own /sys has no such device: read_volumes reads it and finds no id, without an error.
    assert!(read_volumes(&f, &Layout::bitsos()).unwrap().iter().all(|v| v.id.is_none()));
}

/// A kernel id file not in blkid's form is an error that names the file.
#[test]
fn an_id_file_not_in_blkid_s_form_is_an_error_that_names_it() {
    let d = dir("mounts-badid");
    sys_with(&d, "msd1p1", "1a2b-3c4d", "x");
    let v = volumes(&parse_mountinfo(TABLE.as_bytes()).unwrap(), &Layout::bitsos());
    let e = with_ids(v, &d.join("sys")).unwrap_err();
    assert!(matches!(&e, MountsError::Id { text, .. } if text == "1a2b-3c4d"), "{e:?}");
    assert!(e.to_string().contains("msd1p1/id"), "{e}");
}

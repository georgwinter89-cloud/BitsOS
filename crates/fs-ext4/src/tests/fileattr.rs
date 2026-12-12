//! FS_IOC_GETFLAGS through the VFS (`FsOps::fileattr_flags`, `ext4_fileattr_get`): the flags e2fsprogs wrote, only
//! the visible ones, PROJINHERIT never on a regular file, and a directory V2 made carries what Linux's would.

use super::util::*;
use crate::inode::{FL_EXTENTS, FL_HUGE_FILE, FL_PROJINHERIT};
use crate::mount;
use std::process::Command;
use std::format;
use std::string::String;
use std::sync::Arc;
use std::vec::Vec;

const FL_SYNC: u32 = 0x8;
const FL_IMMUTABLE: u32 = 0x10;
const FL_NOATIME: u32 = 0x80;
const FL_CASEFOLD: u32 = 0x4000_0000;
const FL_RESERVED: u32 = 0x8000_0000;

/// `debugfs -w`: the inode field `flags` of each path set, on an image file in the scratch folder.
fn set_flags(s: &Scratch, img: Vec<u8>, sets: &[(&str, u32)]) -> Vec<u8> {
    let p = s.path("flags.img");
    std::fs::write(&p, img).unwrap();
    for (path, v) in sets {
        let o = Command::new("debugfs").env("LC_ALL", "C").args(["-w", "-R", &format!("set_inode_field {path} flags {v:#x}")]).arg(&p).output().unwrap();
        assert!(o.status.success() && !String::from_utf8_lossy(&o.stderr).contains("rror"), "debugfs {path}: {}", String::from_utf8_lossy(&o.stderr));
    }
    std::fs::read(&p).unwrap()
}

fn flags_of(ns: &vfs::MountNs, path: &str) -> u32 {
    let d = ns.lookup(path).unwrap();
    d.sb.ops.as_ref().expect("ext4 has FsOps").fileattr_flags(&d.inode).expect("ext4 answers").unwrap()
}

#[test]
fn getflags_shows_the_visible_inode_flags() {
    let s = Scratch::new();
    let t = s.path("tree");
    std::fs::create_dir_all(t.join("dir")).unwrap();
    std::fs::write(t.join("file"), b"x").unwrap();
    std::fs::write(t.join("big"), b"y").unwrap();
    let img = mkfs(&s, "16M", &["-b", "4096"], Some(&t));
    let img = set_flags(&s, img, &[
        ("/file", FL_EXTENTS | FL_SYNC | FL_IMMUTABLE | FL_PROJINHERIT),
        ("/dir", FL_EXTENTS | FL_NOATIME | FL_PROJINHERIT | FL_CASEFOLD),
        ("/big", FL_EXTENTS | FL_HUGE_FILE | FL_RESERVED),
    ]);
    let ns = vfs::MountNs::new_empty();
    let _v = mount::mount_dev(Arc::new(crate::MemDev::new(img)), None, &ns, "/data", opts()).unwrap();
    assert_eq!(flags_of(&ns, "/data/file"), FL_EXTENTS | FL_SYNC | FL_IMMUTABLE, "a regular file never shows PROJINHERIT");
    assert_eq!(flags_of(&ns, "/data/dir"), FL_EXTENTS | FL_NOATIME | FL_PROJINHERIT | FL_CASEFOLD);
    assert_eq!(flags_of(&ns, "/data/big"), FL_EXTENTS, "HUGE_FILE and the reserved bit are not visible");
    let k = vfs::ops::Ctx::kernel(&ns);
    k.mkdir(None, b"/data/new", 0o755).unwrap();
    assert_eq!(flags_of(&ns, "/data/new"), FL_EXTENTS, "a directory V2 made: extents, as Linux's ext4 makes it");
}

#[test]
fn a_file_system_without_inode_flags_has_no_answer() {
    let ns = vfs::MountNs::new_empty();
    ns.mkdir_p("/tmp").unwrap();
    let d = ns.lookup("/tmp").unwrap();
    assert!(d.sb.ops.as_ref().is_none_or(|o| o.fileattr_flags(&d.inode).is_none()));
}

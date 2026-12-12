//! RV-12 (audit A4): while CONFIG.TXT holds an `mcp=` line nothing removes or renames it away, root (the kernel's
//! own context) included; renaming a file over it stays allowed when the `mcp` line stays. The checks run on what
//! the disk holds under the volume lock, so a write racing the rename cannot carry an unchecked line in.

use super::config::{stick, CFG, CFG_S};
use super::util::*;
use std::vec::Vec;
use uapi::errno::*;
use vfs::abi::{O_CREAT, O_WRONLY};
use vfs::ops::Ctx;
use vfs::pagecache::SyncKind;

const MCP: &[u8] = b"screen=1\nmcp=service\n";

fn write_file(c: &Ctx, path: &[u8], text: &[u8]) {
    let f = c.open(None, path, O_WRONLY | O_CREAT, 0o644).unwrap();
    f.pwrite(0, text).unwrap();
    f.inode().unwrap().sync(SyncKind::Fsync).unwrap();
}

/// CONFIG.TXT holding an mcp line answers EPERM to unlink and to every rename away (another name, folder, over a file); the text stays.
#[test]
fn config_with_mcp_is_never_removed_or_renamed_away() {
    let (dir, dev) = stick("cfg-gone", MCP);
    let vol = mount_stick(&dev);
    let ns = view(&vol);
    let c = Ctx::kernel(&ns);
    assert_eq!(c.unlink(None, CFG).err(), Some(EPERM));
    assert_eq!(c.rename(None, CFG, None, b"/boot/BITSOS2/OLD.TXT", 0).err(), Some(EPERM));
    c.mkdir(None, b"/boot/BITSOS2/keep", 0o755).unwrap();
    assert_eq!(c.rename(None, CFG, None, b"/boot/BITSOS2/keep/CONFIG.TXT", 0).err(), Some(EPERM), "to another folder");
    write_file(&c, b"/boot/BITSOS2/other.txt", b"x=1\n");
    assert_eq!(c.rename(None, CFG, None, b"/boot/BITSOS2/other.txt", 0).err(), Some(EPERM), "over another file");
    assert_eq!(ns.read_file(CFG_S, 1 << 16).unwrap(), MCP);
    drop(ns);
    assert_eq!(get(&save(&dir, &dev), "/BITSOS2/CONFIG.TXT").unwrap(), MCP);
    assert_clean(&dir, &dev.image());
}

/// CONFIG.TXT without an effective mcp line (none, commented out, a longer key) may be renamed and removed, and the disk stays clean.
#[test]
fn config_without_an_effective_mcp_line_may_go() {
    for (k, text) in [&b"screen=1\n"[..], b"screen=1\n# mcp=service\n", b"screen=1\nmcpx=1\n"].into_iter().enumerate() {
        let (dir, dev) = stick(&std::format!("cfg-free{k}"), text);
        let vol = mount_stick(&dev);
        let ns = view(&vol);
        let c = Ctx::kernel(&ns);
        c.rename(None, CFG, None, b"/boot/BITSOS2/OLD.TXT", 0).unwrap();
        c.unlink(None, b"/boot/BITSOS2/OLD.TXT").unwrap();
        drop(ns);
        vol.sync(true).unwrap();
        assert_eq!(get(&save(&dir, &dev), "/BITSOS2/CONFIG.TXT"), None);
        assert_clean(&dir, &dev.image());
    }
}

/// Renaming another file over CONFIG.TXT is EPERM when it would drop or change the mcp line, allowed when it keeps it.
#[test]
fn rename_over_config_keeps_its_mcp_line() {
    let (dir, dev) = stick("cfg-over", MCP);
    let vol = mount_stick(&dev);
    let ns = view(&vol);
    let c = Ctx::kernel(&ns);
    write_file(&c, b"/boot/BITSOS2/new.txt", b"screen=2\n");
    assert_eq!(c.rename(None, b"/boot/BITSOS2/new.txt", None, CFG, 0).err(), Some(EPERM), "drops mcp");
    write_file(&c, b"/boot/BITSOS2/new.txt", b"screen=2\nmcp=kernel\n");
    assert_eq!(c.rename(None, b"/boot/BITSOS2/new.txt", None, CFG, 0).err(), Some(EPERM), "changes mcp");
    write_file(&c, b"/boot/BITSOS2/new.txt", b"screen=2\nmcp=service\n");
    c.rename(None, b"/boot/BITSOS2/new.txt", None, CFG, 0).unwrap();
    assert_eq!(ns.read_file(CFG_S, 1 << 16).unwrap(), b"screen=2\nmcp=service\n");
    drop(ns);
    vol.sync(true).unwrap();
    assert_clean(&dir, &dev.image());
}

/// Audit A4's window: the file's text was checked, then a write landed before it became CONFIG.TXT. Here a cached
/// write that was not yet on the disk when the rename checked: it reaches the disk only through CONFIG.TXT's check.
#[test]
fn a_write_after_the_rename_check_is_checked_as_config() {
    let (dir, dev) = stick("cfg-race", b"screen=1\n");
    let vol = mount_stick(&dev);
    let ns = view(&vol);
    let c = Ctx::kernel(&ns);
    write_file(&c, b"/boot/BITSOS2/new.txt", b"screen=2\n");
    let f = c.open(None, b"/boot/BITSOS2/new.txt", O_WRONLY, 0).unwrap();
    c.rename(None, b"/boot/BITSOS2/new.txt", None, CFG, 0).unwrap();
    f.pwrite(9, b"nvme_write=on\n").unwrap_err();
    // A run the caller checked before the rename (not as CONFIG.TXT) is not written under the lock.
    let ino = ns.lookup(CFG_S).unwrap().inode.meta.ino;
    assert!(!vol.write_data(ino, 0, b"nvme_write=on\n", 14, false).unwrap());
    drop(f);
    drop(ns);
    vol.sync(true).unwrap();
    let on_disk: Vec<u8> = get(&save(&dir, &dev), "/BITSOS2/CONFIG.TXT").unwrap();
    assert_eq!(on_disk, b"screen=2\n");
    assert_clean(&dir, &dev.image());
}

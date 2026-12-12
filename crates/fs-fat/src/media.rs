//! Sticks below /media (Georg 28.11.2026): every FAT32 volume of a USB disk that is not BitsOS's boot stick
//! (`StickMatch::No`; a doubt, the boot stick and every NVMe disk never) is mounted at `/media/<label>` once no
//! disk came or went for 2 s (`stick::settle`), owned by the person (uid=1000,gid=1000 as udisks mounts a stick),
//! and unmounted when the stick is pulled. Its label and id are published under its device name for
//! `/sys/class/block` (`blkid`).
//!
//! Writing: the block layer's rules decide, unchanged (R8a): such a disk takes writes only with CONFIG
//! `usb_msd_write=on` and a clean partition table; otherwise the volume is mounted read-only and the reason
//! logged. A volume mounted for writing gets an area in the disk's FAT gate (`StickGate`), so only the sectors the
//! FAT code announces inside its FATs and data area pass, never a table or a boot sector.
//!
//! Ejecting (`eject`, root only through `/sys/bitsos/eject`; the person asks bitseject): every volume of the stick
//! is made read-only for new writers and unmounted (EBUSY while a file or folder on it is in use: then it stays as
//! it was) with every cached file held, then written back: the unmount prunes the cached files (`vfs::Mount::drop`)
//! and the write-back list only holds them weakly, so without the hold what was written last would be lost.
//! Finally the disk is flushed (SYNCHRONIZE CACHE) and taken off the system (Linux's `udisksctl power-off` takes
//! the device away the same way); it comes back only when it is plugged in again. The write-back runs outside the
//! mount lock (`ONE`): a slow stick holds up its own eject, not the other sticks; a second eject of the same stick
//! meanwhile is EALREADY.

use crate::blkid;
use crate::gate::{DiskDev, StickGate};
use crate::vol::{Options, Volume};
use alloc::format;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use block::mounted::Facts;
use block::{Disk, DiskKind, StickMatch};
use ksync::Mutex;
use uapi::errno::*;
use vfs::{Dentry, SuperBlock};

/// Where sticks are mounted.
pub const ROOT: &str = "/media";
/// The person owning a stick's files (udisks mounts with the seat user's uid=/gid=).
pub const PERSON: (u32, u32) = (1000, 1000);

#[derive(Clone)]
struct Media {
    point: String,
    disk: Weak<Disk>,
    /// The device the volume was mounted from (`/dev/msd1p1`), for the log.
    dev: String,
    vol: Arc<Volume>,
    sb: Arc<SuperBlock>,
    gate: Arc<StickGate>,
    /// Where its area in the gate starts (its first FAT sector on the disk).
    area: u64,
    /// An eject of its disk is running.
    ejecting: bool,
}

static MEDIA: Mutex<Vec<Media>> = Mutex::named("fat.media", Vec::new());
/// The names below /media: a mount picks its name and records it, an eject removes its folder and record, one at a
/// time (two sticks never pick the same name, and no mount takes a folder an eject is about to remove).
static ONE: Mutex<()> = Mutex::named("fat.media.one", ());

/// The file system mounted from `source` (`/dev/msd1p1`) publishes its label and id for `/sys/class/block`.
pub(crate) fn publish(source: &str, vol: &Arc<Volume>) {
    block::mounted::publish(source.trim_start_matches("/dev/"), Arc::downgrade(vol) as Weak<dyn Facts>);
}

pub(crate) fn withdraw(vol: &Arc<Volume>) {
    block::mounted::withdraw(&(Arc::downgrade(vol) as Weak<dyn Facts>));
}

/// The block layer listed USB disk `d` and it is not the boot stick: its volumes are mounted on a thread of its
/// own (this is USB's enumeration thread, B4).
pub(crate) fn plugged(d: &Arc<Disk>) {
    let disk = d.clone();
    if let Err(e) = sched::spawn("fat.media", sched::Class::Normal, move || mount_disk(&disk)) {
        klog::event!(Warn, "fat", "media.spawn_failed", disk = String::from(d.name()), error = format!("{e:?}");
            "no thread for mounting the stick: it is not mounted until it is plugged in again");
    }
}

fn mount_disk(d: &Arc<Disk>) {
    crate::stick::settle();
    if !crate::stick::is_listed(d) || d.kind() != DiskKind::Usb || d.stick() != StickMatch::No {
        klog::event!(Info, "fat", "media.skipped", disk = String::from(d.name()), stick = d.stick() == StickMatch::No; "gone, or no longer told apart from the boot stick");
        return;
    }
    let scan = d.scan();
    let whole = [(0, d.dev_info().blocks)];
    let vols: Vec<(u64, u64)> = if scan.parts.is_empty() { whole.to_vec() } else { scan.parts.iter().map(|p| (p.0, p.1)).collect() };
    for (start, sectors) in vols {
        let dev = crate::stick::source_name(d.name(), start, &scan.parts);
        if let Err(why) = mount_one(d, &dev, start, sectors) {
            klog::event!(Info, "fat", "media.not_mounted", disk = String::from(d.name()), dev = dev, reason = why);
        }
    }
}

/// The name `n` below /media is in use: a stick's, or a folder there that is a mount, no folder or not empty.
fn taken(ns: &vfs::MountNs, n: &str) -> bool {
    let path = format!("{ROOT}/{n}");
    if MEDIA.lock().iter().any(|m| m.point == path) {
        return true;
    }
    match ns.lookup_path(path.as_bytes(), false) {
        Err(ENOENT) => false,
        Ok(p) if !p.is_mount_root() && p.dentry.is_dir() => ns.list_dir(&path).map_or(true, |l| !l.is_empty()),
        _ => true,
    }
}

/// Whether a FAT32 file system starts at `start`: looked at before the disk gets a gate, which refuses every write
/// the FAT code did not announce (a disk without a FAT volume keeps its plain write rules).
fn holds_fat32(d: &Arc<Disk>, start: u64, sectors: u64) -> Result<(), &'static str> {
    let ss = d.block_size() as usize;
    let mut b0 = alloc::vec![0u8; ss];
    d.read(start, &mut b0, devmodel::block::IoPriority::Normal).map_err(|_| "boot sector unreadable")?;
    crate::bpb::parse(&b0, ss, sectors).map(|_| ())
}

fn mount_one(d: &Arc<Disk>, dev: &str, start: u64, sectors: u64) -> Result<(), &'static str> {
    if let Err(why) = holds_fat32(d, start, sectors) {
        klog::event!(Debug, "fat", "media.boot_sector", dev = String::from(dev), detail = why);
        return Err("no FAT32 file system there (BitsOS mounts FAT32 sticks only)");
    }
    let _one = ONE.lock();
    let gate = crate::stick::gate_for(d);
    let fat = Arc::new(DiskDev::new(d.clone(), start, sectors, Some(gate.clone())));
    let vol = Volume::mount(fat, Options { writable: false, stick: false, owner: PERSON }, crate::stick::CLOCK)?;
    let g = &vol.geo;
    let area = start + g.reserved;
    let info = d.device().info();
    let sw = block::policy::switches();
    // The block layer's own rules first (the gate is ours), then the disk's last word with the area armed.
    let mut refused = block::policy::decide(d.kind(), info.read_only, &d.scan().verdict(), d.stick(), sw).err().map(|r| r.as_str());
    if refused.is_none() {
        gate.arm(area, start + g.total, g.fsinfo.map(|s| start + s));
        refused = match d.write_policy() {
            Ok(()) if vol.allow_writes() => None,
            Ok(()) => Some("one FAT, or the FATs are not mirrored"),
            Err(r) => Some(r.as_str()),
        };
        if refused.is_some() {
            gate.close(area);
        }
    }
    let rw = refused.is_none();
    let ns = vfs::root_ns();
    let label = blkid::label(&vol.label, &vol.geo.label);
    let name = blkid::mount_name(label.as_deref(), |n| taken(&ns, n));
    let point = format!("{ROOT}/{name}");
    let m = match crate::glue::mount(&vol, &ns, &point, !rw) {
        Ok(m) => m,
        Err(e) => {
            gate.close(area);
            klog::event!(Warn, "fat", "media.mount_failed", dev = String::from(dev), point = point, errno = e);
            return Err("mounting below /media failed");
        }
    };
    m.sb.set_source(dev);
    publish(dev, &vol);
    let w: Weak<dyn vfs::writeback::Flush> = Arc::downgrade(&vol) as Weak<dyn vfs::writeback::Flush>;
    if vfs::writeback::register_fs(w).is_err() {
        klog::event!(Warn, "fat", "media.no_sync_hook", point = point.clone(); "sync(2) will not reach the stick's FSInfo and cache flush; ejecting still does");
    }
    MEDIA.lock().push(Media { point: point.clone(), disk: Arc::downgrade(d), dev: String::from(dev), vol: vol.clone(), sb: m.sb.clone(), gate, area, ejecting: false });
    // Not the id: a stick's serial is for /sys/class/block, not for logs that leave the machine.
    klog::event!(Info, "fat", "media.mounted", disk = String::from(d.name()), dev = String::from(dev), point = point.clone(),
        rw = rw, reason = refused.unwrap_or("writable for the person"));
    // The stick may have gone between the scan and the record (its `gone` found nothing to undo).
    if !crate::stick::is_listed(d) {
        gone(d);
    }
    Ok(())
}

/// The stick `d` was pulled: its volumes take no more calls (EIO) and their mounts go.
pub(crate) fn gone(d: &Arc<Disk>) {
    let me = Arc::downgrade(d);
    let gone: Vec<Media> = {
        let mut l = MEDIA.lock();
        let (out, keep) = core::mem::take(&mut *l).into_iter().partition(|m| Weak::ptr_eq(&m.disk, &me));
        *l = keep;
        out
    };
    let ns = vfs::root_ns();
    for m in gone {
        m.vol.set_gone();
        m.gate.close(m.area);
        withdraw(&m.vol);
        let r = ns.lookup_path(m.point.as_bytes(), false).and_then(|p| ns.umount_recursive(&p));
        let dir = ns.remove(&m.point).err().unwrap_or(0);
        klog::event!(Warn, "fat", "media.gone", dev = m.dev, point = m.point, umount = r.err().unwrap_or(0), rmdir = dir;
            "the stick was pulled without ejecting: unmounted, writes not yet on it are lost");
    }
}

/// The mount points of the sticks, one per line (`/sys/bitsos/eject` read).
pub fn points() -> String {
    MEDIA.lock().iter().map(|m| m.point.as_str()).collect::<Vec<_>>().join("\n")
}

/// Every cached node below `root`, held so a file written before the unmount stays in memory until it is on the
/// stick (the last mount's end prunes the tree, `vfs::Mount::drop`).
fn cached_tree(root: &Arc<Dentry>) -> Vec<Arc<Dentry>> {
    let (mut out, mut work) = (Vec::new(), alloc::vec![root.clone()]);
    while let Some(d) = work.pop() {
        work.extend(d.cached_children());
        out.push(d);
    }
    out
}

/// Ejects the stick mounted at `point` (see the module text). ENOENT: no stick is mounted there; ENODEV: it went
/// meanwhile; EPERM: its disk is no plain USB stick (never the boot stick, never an internal disk); EALREADY: it is
/// being ejected; EBUSY: a file or folder on it is in use, or something is mounted over it; EIO: writing it back
/// failed (it is unmounted but not safe to pull).
pub fn eject(point: &str) -> Result<(), i64> {
    let (disk, mine) = {
        let _one = ONE.lock();
        let mut l = MEDIA.lock();
        let me = l.iter().find(|m| m.point == point).ok_or(ENOENT)?;
        if me.ejecting {
            return Err(EALREADY);
        }
        let disk = me.disk.clone();
        let mine: Vec<&mut Media> = l.iter_mut().filter(|m| Weak::ptr_eq(&m.disk, &disk)).collect();
        let disk = disk.upgrade().ok_or(ENODEV)?;
        // The second layer behind bitseject: only a plain USB stick (the boot stick and internal disks are never here).
        if disk.kind() != DiskKind::Usb || disk.stick() != StickMatch::No {
            klog::event!(Warn, "fat", "eject.refused", disk = String::from(disk.name()), kind = disk.kind().as_str(); "not a plain USB stick");
            return Err(EPERM);
        }
        let mut copy = Vec::new();
        for m in mine {
            m.ejecting = true;
            copy.push(m.clone());
        }
        (disk, copy)
    };
    let r = unmount_all(&mine);
    if r.is_err() {
        for m in MEDIA.lock().iter_mut().filter(|m| mine.iter().any(|e| e.point == m.point)) {
            m.ejecting = false;
        }
        return r;
    }
    let name = String::from(disk.name());
    let removed = block::unregister(&name);
    klog::event!(Info, "fat", "media.ejected", disk = name, removed = removed; "written back, flushed and taken off the system: safe to pull");
    Ok(())
}

/// The unmounts and write-backs of `eject`, volume by volume; Err stops at the first volume that stays.
fn unmount_all(mine: &[Media]) -> Result<(), i64> {
    let ns = vfs::root_ns();
    for m in mine {
        let p = ns.lookup_path(m.point.as_bytes(), false)?;
        if !p.is_mount_root() {
            klog::event!(Warn, "fat", "eject.not_mounted", point = m.point.clone(); "the stick's mount is gone (unmounted by hand)");
            return Err(ENOENT);
        }
        if !Arc::ptr_eq(&p.mnt.sb, &m.sb) {
            klog::event!(Info, "fat", "eject.busy", point = m.point.clone(); "something is mounted over the stick");
            return Err(EBUSY);
        }
        let was_ro = m.sb.is_ro();
        m.sb.set_ro(true);
        let held = cached_tree(&p.dentry);
        if let Err(e) = ns.umount_user(p, 0) {
            m.sb.set_ro(was_ro);
            klog::event!(Info, "fat", "eject.busy", point = m.point.clone(), errno = e; "a file or folder on the stick is in use: it stays mounted");
            return Err(e);
        }
        let pass = vfs::writeback::sync_durable();
        let synced = m.vol.sync(true);
        drop(held);
        m.vol.set_read_only();
        m.gate.close(m.area);
        withdraw(&m.vol);
        let dir = {
            let _one = ONE.lock();
            let dir = ns.remove(&m.point).err().unwrap_or(0);
            MEDIA.lock().retain(|x| x.point != m.point);
            dir
        };
        if pass.failed > 0 || synced.is_err() {
            klog::event!(Warn, "fat", "eject.unsafe", dev = m.dev.clone(), point = m.point.clone(), failed_files = pass.failed, errno = synced.err().unwrap_or(0);
                "unmounted, but writing back failed: what was written last may not be on the stick");
            return Err(EIO);
        }
        klog::event!(Info, "fat", "eject.unmounted", dev = m.dev.clone(), point = m.point.clone(), written_back = pass.flushed, rmdir = dir);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::util::{load, mkfs, mount_plain, scratch};
    use vfs::ops::Ctx;

    /// The real `taken` against a real view: a stick's mount, a folder with something in it and a plain file take
    /// their names; an empty folder and a missing name are free. A taken label gets `USB-Stick`, then `USB-Stick 2`.
    #[test]
    fn a_taken_name_below_media_gets_the_plain_numbered_one() {
        let dir = scratch("media-taken");
        let ns = vfs::MountNs::new_empty();
        let a = mount_plain(&load(&mkfs(&dir, 40, 1, "DATEN")));
        crate::glue::mount(&a, &ns, "/media/DATEN", false).unwrap();
        let k = Ctx::kernel(&ns);
        k.mkdir(None, b"/media/Ordner", 0o755).unwrap();
        drop(k.open(None, b"/media/Ordner/brief.txt", vfs::abi::O_WRONLY | vfs::abi::O_CREAT, 0o644).unwrap());
        drop(k.open(None, b"/media/datei", vfs::abi::O_WRONLY | vfs::abi::O_CREAT, 0o644).unwrap());
        k.mkdir(None, b"/media/leer", 0o755).unwrap();
        let t = |n: &str| taken(&ns, n);
        assert_eq!([t("DATEN"), t("Ordner"), t("datei"), t("leer"), t("fehlt")], [true, true, true, false, false]);
        assert_eq!(blkid::mount_name(Some("DATEN"), t), "USB-Stick");
        assert_eq!(blkid::mount_name(Some("Ordner"), t), "USB-Stick");
        assert_eq!(blkid::mount_name(Some("leer"), t), "leer", "an empty folder is reused (one an earlier stick left)");
        let b = mount_plain(&load(&mkfs(&scratch("media-taken-2"), 40, 1, "DATEN")));
        crate::glue::mount(&b, &ns, "/media/USB-Stick", false).unwrap();
        assert_eq!(blkid::mount_name(Some("DATEN"), |n| taken(&ns, n)), "USB-Stick 2");
        assert_eq!(blkid::mount_name(None, |n| taken(&ns, n)), "USB-Stick 2");
    }

    /// A second eject of a stick whose eject is running is EALREADY before anything else is looked at: here its
    /// disk is gone, which without the mark answers ENODEV. That a refused eject (EBUSY) clears the mark again is
    /// the sticks ktest's: its free eject after the busy one would be EALREADY.
    #[test]
    fn a_stick_being_ejected_answers_ealready() {
        let dir = scratch("media-ejecting");
        let ns = vfs::MountNs::new_empty();
        let vol = mount_plain(&load(&mkfs(&dir, 40, 1, "AUSWURF")));
        let m = crate::glue::mount(&vol, &ns, "/media/AUSWURF", false).unwrap();
        let point = String::from("/media/AUSWURF");
        let rec = Media { point: point.clone(), disk: Weak::new(), dev: "/dev/msd9p1".into(), vol, sb: m.sb.clone(), gate: StickGate::new(), area: 0, ejecting: true };
        MEDIA.lock().push(rec);
        assert_eq!(eject(&point), Err(EALREADY));
        MEDIA.lock().iter_mut().filter(|x| x.point == point).for_each(|x| x.ejecting = false);
        assert_eq!(eject(&point), Err(ENODEV), "without the mark it goes on to the disk");
        MEDIA.lock().retain(|x| x.point != point);
    }
}

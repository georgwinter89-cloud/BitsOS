//! W67 (the Steam jam): a change of names never waits for the device while the VFS's names lock (`vfs.sb.ns`) or
//! the volume lock is held where others need it. Judged by order, not by time: the device's writes are held shut
//! (`Slow`) while one thread is at them, and the other change must finish before they open. Before W67 a
//! rename over a file wrote that file's data under the names lock, a change past a quarter of the log wrote the
//! commit itself, and a directory's fsync emptied the whole log under `ext4.vol`.

use super::flight::{slow_dev, Slow};
use super::gate::{bounded, wait_inside, Opener, LIMIT};
use super::util::*;
use crate::dev::{Dev, MemDev};
use crate::mount;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::{format, vec};
use vfs::abi::{O_CREAT, O_DIRECTORY, O_RDONLY, O_RDWR, RENAME_EXCHANGE, RENAME_NOREPLACE};
use vfs::ops::Ctx;
use vfs::pagecache::SyncKind;

/// A volume on a device that holds every write while its gate is shut (`Slow` with no size limit), mounted at /data.
fn gated(s: &Scratch, extra: &[&str]) -> (Arc<Slow>, Arc<vfs::MountNs>, Arc<crate::Volume>) {
    let gate = slow_dev(s, "64M", extra, 1);
    let ns = Arc::new(vfs::MountNs::new_empty());
    let (vol, _m) = mount::mount_dev(gate.clone(), None, &ns, "/data", opts()).unwrap();
    (gate, ns, vol)
}

/// A rename over an existing file writes the renamed file's data first (auto_da_alloc), before the names lock: a
/// create, a chmod and an unlink of other files finish while that data waits at the device, and the rename ends
/// after the gate opens with the new name holding the data. Fails while the write runs under `vfs.sb.ns`.
#[test]
fn a_rename_over_a_file_writes_its_data_before_the_names_lock() {
    let s = Scratch::new();
    let (gate, ns, _vol) = gated(&s, &[]);
    ns.create_file_bytes(b"/data/target", 0o600, b"old").unwrap();
    ns.create_file_bytes(b"/data/other", 0o600, b"other").unwrap();
    ns.lookup("/data/other").unwrap().inode.sync(SyncKind::Fsync).unwrap();
    let c = Ctx::kernel(&ns);
    let f = c.open(None, b"/data/target.tmp", O_RDWR | O_CREAT, 0o600).unwrap();
    f.pwrite(0, &vec![7u8; 64 << 10]).unwrap();
    drop(f);

    gate.shut.store(true, Ordering::Release);
    let _open = Opener(gate.clone());
    let n1 = ns.clone();
    let renamer = std::thread::spawn(move || Ctx::kernel(&n1).rename(None, b"/data/target.tmp", None, b"/data/target", 0));
    wait_inside(&gate, 1);

    let limit = LIMIT;
    let n = ns.clone();
    let made = bounded("a create", limit, move || Ctx::kernel(&n).open(None, b"/data/new", O_RDWR | O_CREAT, 0o600).map(|_| ())).unwrap();
    assert_eq!(made, Ok(()));
    let n = ns.clone();
    let chmod = bounded("a chmod", limit, move || {
        let p = n.lookup_path(b"/data/other", true)?;
        Ctx::kernel(&n).setattr(&p, |_| vfs::setattr::chmod(0o640))
    })
    .unwrap();
    assert_eq!(chmod, Ok(()));
    let n = ns.clone();
    let gone = bounded("an unlink", limit, move || Ctx::kernel(&n).unlink(None, b"/data/other")).unwrap();
    assert_eq!(gone, Ok(()));
    assert!(!renamer.is_finished(), "the rename returned before the renamed file's data was written");

    gate.shut.store(false, Ordering::Release);
    renamer.join().unwrap().unwrap();
    assert_eq!(ns.read_file("/data/target", 1 << 20).map(|b| b.len()), Ok(64 << 10));
}

/// A change past a quarter of the log does not write the commit itself but asks the flusher for a pass: a create
/// finishes while the device's writes are shut, the flusher's wait ends, and the log still holds the running
/// transaction. Fails when the change commits first (it waits at the shut gate), or when it does not ask the flusher
/// (the transaction would grow to half the log, where a change commits itself again).
#[test]
fn a_change_past_a_quarter_of_the_log_leaves_the_commit_to_the_flusher() {
    let s = Scratch::new();
    // The smallest log mkfs makes, so a few hundred creates pass a quarter of it.
    let (gate, ns, vol) = gated(&s, &["-J", "size=1"]);
    let c = Ctx::kernel(&ns);
    let mut made = 0;
    while !vol.lock().jnl.as_ref().unwrap().want_commit {
        let d = format!("/data/d{}", made / 16);
        if made % 16 == 0 {
            c.mkdir(None, d.as_bytes(), 0o700).unwrap();
        }
        c.open(None, format!("{d}/f{made}").as_bytes(), O_RDWR | O_CREAT, 0o600).unwrap();
        made += 1;
        assert!(made < 20_000, "the log never reached a quarter");
    }
    assert_eq!(vol.lock().journal_need_commit(), Some(crate::state::CommitDue::Flusher), "past a quarter, below half: not urgent");

    // This thread stands in for the flusher (`vfs-sys` waits so between its passes): a request made before is taken
    // first, then it waits for the next one with a period far beyond the test.
    vfs::writeback::wait_for_work(0);
    let flusher = std::thread::spawn(|| {
        let t = std::time::Instant::now();
        vfs::writeback::wait_for_work(600_000_000_000);
        t.elapsed()
    });
    gate.shut.store(true, Ordering::Release);
    let _open = Opener(gate.clone());
    let n = ns.clone();
    let r = bounded("a create past the commit point", LIMIT, move || Ctx::kernel(&n).open(None, b"/data/late", O_RDWR | O_CREAT, 0o600).map(|_| ()))
        .unwrap();
    assert_eq!(r, Ok(()));
    assert_eq!(gate.inside.load(Ordering::Acquire), 0, "nothing was written to the device");
    let asked = bounded("the flusher's wait", LIMIT, move || flusher.join().unwrap()).expect("the change past a quarter did not ask the flusher for a pass");
    assert!(asked < LIMIT, "the flusher was asked only after {asked:?}");
    gate.shut.store(false, Ordering::Release);
    vfs::writeback::Flush::flush(&*vol, SyncKind::Background).unwrap();
    assert!(!vol.lock().jnl.as_ref().unwrap().want_commit, "the flusher's commit took the transaction");
}

/// fsync of a directory commits, durably, but does not empty the log under the volume lock (`sync_fs`'s home
/// writes): the volume stays "in use" on disk, and a second mount replays the commit. Fails while the directory's
/// fsync runs `sync_fs` (the volume is clean afterwards).
#[test]
fn a_directory_fsync_commits_without_emptying_the_log() {
    let s = Scratch::new();
    let (gate, ns, vol) = gated(&s, &[]);
    let c = Ctx::kernel(&ns);
    c.mkdir(None, b"/data/dir", 0o700).unwrap();
    c.open(None, b"/data/dir/f", O_RDWR | O_CREAT, 0o600).unwrap();
    let d = c.open(None, b"/data/dir", O_RDONLY | O_DIRECTORY, 0).unwrap();
    d.file.fsync().unwrap();
    {
        let st = vol.lock();
        assert!(st.dirty, "the directory's fsync marked the volume clean (it emptied the log)");
        let j = st.jnl.as_ref().unwrap();
        assert!(j.run.is_empty() && j.committing.is_none(), "the directory's fsync left a transaction uncommitted");
    }
    let (_d, v2) = mount(gate.mem.image());
    assert!(lookup(&v2, "/dir/f") != 0, "the committed create is on the disk after a replay");
}

/// A memory device with a cache the test empties (`cool`): a block not read since is a miss for the volume's
/// no-I/O reads (`read_cached`), and each real read notes whether the volume lock was held at the time.
struct Cooling {
    mem: MemDev,
    vol: std::sync::OnceLock<std::sync::Weak<crate::Volume>>,
    cold: AtomicBool,
    warm: std::sync::Mutex<std::collections::BTreeSet<u64>>,
    /// Blocks (of 4 KiB) whose first read after `cool` ran with the volume lock held.
    under_lock: std::sync::Mutex<std::collections::BTreeSet<u64>>,
}

impl Cooling {
    fn cool(&self) {
        self.warm.lock().unwrap().clear();
        self.under_lock.lock().unwrap().clear();
        self.cold.store(true, Ordering::Release);
    }
    fn locked(&self) -> bool {
        self.vol.get().and_then(|w| w.upgrade()).is_some_and(|v| v.st.is_locked())
    }
}

impl Dev for Cooling {
    fn size(&self) -> u64 {
        self.mem.size()
    }
    fn read(&self, at: u64, buf: &mut [u8]) -> Result<(), i64> {
        if self.cold.load(Ordering::Acquire) {
            for b in at / 4096..(at + buf.len() as u64).div_ceil(4096) {
                if self.warm.lock().unwrap().insert(b) && self.locked() {
                    self.under_lock.lock().unwrap().insert(b);
                }
            }
        }
        self.mem.read(at, buf)
    }
    fn read_cached(&self, at: u64, buf: &mut [u8]) -> Result<bool, i64> {
        let cold = self.cold.load(Ordering::Acquire);
        if cold && !(at / 4096..(at + buf.len() as u64).div_ceil(4096)).all(|b| self.warm.lock().unwrap().contains(&b)) {
            return Ok(false);
        }
        self.mem.read(at, buf).map(|()| true)
    }
    fn write(&self, at: u64, data: &[u8]) -> Result<(), i64> {
        self.mem.write(at, data)
    }
    fn flush(&self) -> Result<(), i64> {
        self.mem.flush()
    }
}

/// A create and a write step read the blocks they need (the directory's group's inode bitmap and the inode-table
/// block of the new inode; the block bitmap the new blocks come from) before the volume lock: a block the device's
/// cache lacks is read with the lock released (`create_probe`, `write_probe` through `read_op`). Fails while those
/// reads come first under `ext4.vol` (where a create also holds the VFS's names lock).
#[test]
fn a_create_and_a_write_step_read_their_metadata_before_the_volume_lock() {
    let s = Scratch::new();
    let dev = Arc::new(Cooling {
        mem: MemDev::new(mkfs(&s, "64M", &["-b", "4096"], None)),
        vol: std::sync::OnceLock::new(),
        cold: AtomicBool::new(false),
        warm: Default::default(),
        under_lock: Default::default(),
    });
    let vol = crate::Volume::mount(dev.clone(), opts()).unwrap();
    assert!(dev.vol.set(Arc::downgrade(&vol)).is_ok());
    let first = super::write::file(&vol, crate::inode::ROOT, "first");
    super::flight::step(&vol, first, 0, &vec![1u8; 8192], 8192).unwrap();
    vol.flush().unwrap();

    dev.cool();
    let ino = super::write::file(&vol, crate::inode::ROOT, "second");
    let (ibitmap, itable) = {
        let st = vol.lock();
        (st.gd.inode_bitmap(0), st.inode_loc(ino).unwrap().0)
    };
    let under = dev.under_lock.lock().unwrap().clone();
    assert!(!under.contains(&ibitmap) && !under.contains(&itable), "the create read its inode bitmap ({ibitmap}) or inode-table block ({itable}) under the lock: {under:?}");

    dev.cool();
    super::flight::step(&vol, ino, 0, &vec![2u8; 16384], 16384).unwrap();
    let under = dev.under_lock.lock().unwrap().clone();
    assert!(under.is_empty(), "the write step read blocks under the volume lock: {under:?}");
}

/// A rename that replaces no file writes no file's data first, and neither does one its caller may not do:
/// RENAME_NOREPLACE onto an existing name answers EEXIST, RENAME_EXCHANGE swaps the two names, and a user without
/// write permission on the folder gets EACCES, each while every device write is held shut. Fails while the renamed
/// file's data is written before those checks (each call then waits at the shut gate).
#[test]
fn a_rename_that_replaces_no_file_writes_no_data_first() {
    let s = Scratch::new();
    let (gate, ns, _vol) = gated(&s, &[]);
    ns.create_file_bytes(b"/data/target", 0o644, b"old").unwrap();
    let c = Ctx::kernel(&ns);
    let f = c.open(None, b"/data/target.tmp", O_RDWR | O_CREAT, 0o644).unwrap();
    f.pwrite(0, &vec![7u8; 64 << 10]).unwrap();
    drop(f);
    gate.shut.store(true, Ordering::Release);
    let _open = Opener(gate.clone());
    let rename = |what: &str, uid: u32, flags: u64| {
        let n = ns.clone();
        bounded(what, LIMIT, move || {
            let mut c = Ctx::kernel(&n);
            c.cred = vfs::Cred { uid, gid: uid };
            c.rename(None, b"/data/target.tmp", None, b"/data/target", flags)
        })
        .unwrap()
    };
    assert_eq!(rename("RENAME_NOREPLACE onto an existing name", 0, RENAME_NOREPLACE), Err(crate::errno::EEXIST));
    assert_eq!(rename("RENAME_EXCHANGE", 0, RENAME_EXCHANGE), Ok(()));
    assert_eq!(rename("a rename the user may not do", 1000, 0), Err(crate::errno::EACCES));
    assert_eq!(gate.inside.load(Ordering::Acquire), 0, "a file's data was written for a rename that replaces nothing");
    gate.shut.store(false, Ordering::Release);
    assert_eq!(ns.read_file("/data/target", 1 << 20).map(|b| b.len()), Ok(64 << 10), "the exchange put the data under the name");
}

/// A write-back step of the renamed file that took its pages after `before_replace` (the flusher's: the pages are
/// no longer dirty, its size not booked yet) is still at the device when the rename has the names lock: the rename
/// waits for it there, so the new name joins the journal after the step's `write_end` (auto_da_alloc's order). The
/// file system's `rename` is called as the VFS calls it, under `lock_names`. Fails while the rename under the lock
/// looks only at dirty pages (it returns while the step is still held at the device).
#[test]
fn a_rename_under_the_names_lock_waits_for_the_files_write_back_step() {
    let s = Scratch::new();
    let dev = slow_dev(&s, "64M", &[], 64 << 10);
    let ns = Arc::new(vfs::MountNs::new_empty());
    let (_vol, _m) = mount::mount_dev(dev.clone(), None, &ns, "/data", opts()).unwrap();
    ns.create_file_bytes(b"/data/target", 0o600, b"old").unwrap();
    let f = Ctx::kernel(&ns).open(None, b"/data/target.tmp", O_RDWR | O_CREAT, 0o600).unwrap();
    f.pwrite(0, &vec![7u8; 128 << 10]).unwrap();
    drop(f);
    let (old, target) = (ns.lookup("/data/target.tmp").unwrap(), ns.lookup("/data/target").unwrap());

    dev.shut.store(true, Ordering::Release);
    let _open = Opener(dev.clone());
    let i = old.inode.clone();
    let step = std::thread::spawn(move || i.sync(SyncKind::Background));
    wait_inside(&dev, 1);
    assert_eq!(old.inode.page_cache().map(|c| c.own_dirty()), Some(0), "the step took the file's pages");
    let renamer = std::thread::spawn(move || {
        let (sb, dir) = (old.sb.clone(), old.parent().unwrap());
        let _names = sb.lock_names();
        sb.ops.as_ref().unwrap().rename(&dir, &old, &dir, b"target", Some(&target))
    });
    let mut returned_while_held = false;
    for _ in 0..300 {
        if renamer.is_finished() {
            returned_while_held = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    dev.shut.store(false, Ordering::Release);
    step.join().unwrap().unwrap();
    renamer.join().unwrap().unwrap();
    assert!(!returned_while_held, "the rename was booked while the file's write-back step was at the device");
}

/// A transaction written around the log marks the volume for e2fsck; a directory's fsync (syncfs's path too) while
/// the mark is set makes the volume clean: the image as it is then (a cut right after) mounts writable. Fails while
/// that sync only commits (the mark stays until unmount, and a cut makes the next mount read-only).
#[test]
fn a_directory_fsync_clears_the_mark_of_a_write_around() {
    let s = Scratch::new();
    let (gate, ns, vol) = gated(&s, &[]);
    let c = Ctx::kernel(&ns);
    c.mkdir(None, b"/data/dir", 0o700).unwrap();
    let d = c.open(None, b"/data/dir", O_RDONLY | O_DIRECTORY, 0).unwrap();
    d.file.fsync().unwrap();
    vol.lock().jnl.as_mut().unwrap().test_cap = 4;
    let around = crate::journal::too_big();
    c.mkdir(None, b"/data/dir/big", 0o700).unwrap();
    assert!(crate::journal::too_big() > around, "no transaction went around the log");
    // The superblock at its offset: in the volume's copy at 0, on the disk at 1024.
    let marked = |sb: &[u8], at: usize| crate::le::g16(sb, at + crate::sb::STATE) & crate::sb::STATE_ERROR != 0;
    assert!(marked(&vol.lock().sb, 0), "the write-around marked the volume");
    d.file.fsync().unwrap();
    let img = gate.mem.image();
    assert!(!marked(&img, 1024), "the mark stayed on the disk after the directory's fsync");
    let v2 = crate::Volume::mount(Arc::new(MemDev::new(img)), opts()).unwrap();
    assert!(v2.writable(), "the image after the fsync mounts read-only");
}

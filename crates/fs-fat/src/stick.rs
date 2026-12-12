//! The boot volume at `/boot` (kernel side): the USB stick, or the ESP on the NVMe that `nvme_boot=` names.
//!
//! When the block layer lists a USB or NVMe disk it recognised as the boot volume's (`StickMatch::Yes`: a partition
//! start or block 0 holds the 96 bytes bitsboot read from the boot volume), this module plugs its write gate into
//! the volume's disk, mounts the FAT32 volume there at `/boot` and decides whether it may be written. **All** of
//! these must hold, else the volume is mounted read-only and the first reason that failed is logged (R8b: a doubt
//! refuses the write; V1 `fs/stickid.asm`):
//! 1. bitsboot handed over `\BITSOS2\STICK.ID` and the volume's own `\BITSOS2\STICK.ID` holds the same 32 hex
//!    digits;
//! 2. the volume label is `BITSOS` (the stick tool's rule, BT-3);
//! 3. exactly one USB or NVMe disk matches the boot volume and none is a doubt (`StickMatch::Unknown`): a cloned
//!    stick or one whose partition starts could not be read turns writing off for both; the stick plugged in
//!    beside an NVMe boot (another block 0) is an ordinary disk;
//! 4. the device is not write-protected and the volume has two mirrored FATs; on a USB stick the partition table
//!    is clean (no Windows/EFI partition, R8a); on an NVMe disk the volume is exactly the ESP `nvme_boot=` names
//!    beside `nvme_data=`'s armed window (`block::gpt::window::boot_esp`, Georg 6.11.2026), and its writes go
//!    through a second window of exactly that range (`Disk::open_boot_window`, both layers).
//!
//! The volume is mounted read-only at once and writing is decided only after no disk came or went for 2 s, so a
//! clone plugged in with the stick is seen first. A USB disk that might be the stick appearing later turns
//! writing off for good (`set_read_only`).
//!
//! The write gate (`StickGate`) is the block layer's last word on this disk: it allows exactly the sectors the
//! FAT code announces while it writes them (`DiskDev::write`), and only inside the FATs, the data area and the
//! FSInfo sector; never the partition table, the boot sector or its backup, and nothing at all unless armed.

pub use crate::stick_rules::{Facts, parse_stick_id, source_name, verdict};
use crate::vol::{Clock, Options, Volume};
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use block::{Disk, DiskKind, StickMatch};
pub use crate::gate::{DiskDev, StickGate};
use core::sync::atomic::{AtomicBool, Ordering};
use ksync::{Mutex, SpinLock};
use uapi::errno::*;

/// Where the stick is mounted in the boot view.
pub const MOUNT: &str = "/boot";

struct Mounted {
    disk: String,
    /// The disk the volume sits on (a name can come back with a new disk after a re-plug): the stick, or the
    /// ESP's stacked partition disk.
    dref: Weak<Disk>,
    /// The whole disk bitsboot's block 0 matched: the stick itself, or the NVMe namespace.
    whole: Weak<Disk>,
    nvme: bool,
    vol: Arc<Volume>,
    gate: Arc<StickGate>,
}

impl Mounted {
    /// No more writes: the FAT gate and, on the NVMe, the boot ESP's window at both layers.
    fn shut(&self) {
        self.gate.disarm();
        if self.nvme
            && let Some(w) = self.whole.upgrade()
        {
            w.close_boot_window();
        }
    }
}

static MOUNTED: Mutex<Option<Mounted>> = Mutex::named("fat.stick", None);
/// The mounted volume's write decision is made (`stick.decided`, either way): until then it is read-only only for
/// now, while USB settles and the identity is checked (on the Gaming-PC's NVMe about two seconds after the desktop
/// came, 11.12.2026), and whoever waits for writing must ask again instead of giving up.
static DECIDED: AtomicBool = AtomicBool::new(false);

/// Whether the mounted volume's write decision is made (false while none is mounted).
pub fn write_decided() -> bool {
    DECIDED.load(Ordering::Acquire) && MOUNTED.lock().is_some()
}
/// A mount is under way (two registrations of the stick never mount twice).
static MOUNTING: AtomicBool = AtomicBool::new(false);
/// Why the last mount attempt left the stick read-only or unmounted (for the ktests and MCP checks).
static LAST: SpinLock<Option<&'static str>> = SpinLock::named("fat.stick.last", None);
static GATES: SpinLock<Vec<(Weak<Disk>, Arc<StickGate>)>> = SpinLock::named("fat.stick.gates", Vec::new());
/// A stick whose mount thread could not be started: tried again at the next disk event and by `wait_mounted`
/// (never mounted inline in the block layer's listener: that is USB's enumeration thread, B4).
static PENDING: SpinLock<Option<Arc<Disk>>> = SpinLock::named("fat.stick.pending", None);

/// The mounted boot stick's volume, if any.
pub fn volume() -> Option<Arc<Volume>> {
    MOUNTED.lock().as_ref().map(|m| m.vol.clone())
}

/// The SYS API on the mounted stick (`sysapi::Sys` at `/boot` of the boot view).
pub fn with_sys<R>(f: impl FnOnce(&crate::sysapi::Sys<'_>) -> R) -> Result<R, i64> {
    let vol = volume().ok_or(ENODEV)?;
    let ns = vfs::root_ns();
    Ok(f(&crate::sysapi::Sys { vol: &vol, ns: &ns, mount: MOUNT }))
}

/// CRASHDISK: the panic record's area (`crash_area`) on the mounted boot volume.
pub fn with_crash_area<R>(f: impl FnOnce(&crate::crash_area::Area<'_>) -> R) -> Result<R, i64> {
    let vol = volume().ok_or(ENODEV)?;
    let ns = vfs::root_ns();
    Ok(f(&crate::crash_area::Area { vol: &vol, ns: &ns, mount: MOUNT }))
}

/// GP-START: [`Volume::allocate_unzeroed`] for the empty file at `path` below `/boot/BITSOS2/` of the boot view (the
/// stick's data image while it is made, `fs-ext4` data.rs). Kernel only.
pub fn allocate_unzeroed(path: &str, bytes: u64) -> Result<(), i64> {
    let vol = volume().ok_or(ENODEV)?;
    if !path.strip_prefix(MOUNT).is_some_and(|p| p.starts_with("/BITSOS2/")) {
        return Err(EPERM);
    }
    let found = vfs::root_ns().lookup_path(path.as_bytes(), false)?;
    vol.allocate_unzeroed(found.dentry.inode.meta.ino, bytes)
}

/// The whole disk the mounted boot volume lies on (the stick, or the NVMe namespace holding the ESP).
pub fn whole_disk() -> Option<Arc<Disk>> {
    MOUNTED.lock().as_ref().and_then(|m| m.whole.upgrade())
}

/// The mounted boot volume lies on an NVMe disk (no data.img there: fs-ext4's fallback is the stick's).
pub fn on_nvme() -> bool {
    MOUNTED.lock().as_ref().is_some_and(|m| m.nvme)
}

/// The block disk the mounted boot volume sits on (`msd0`, `nvme0n1p3`).
pub fn disk_name() -> Option<String> {
    MOUNTED.lock().as_ref().map(|m| m.disk.clone())
}

/// Disks that may hold the boot volume: USB sticks and NVMe namespaces (their partitions are matched through them).
fn boot_kind(k: DiskKind) -> bool {
    matches!(k, DiskKind::Usb | DiskKind::Nvme)
}

fn boot_counts() -> (usize, usize) {
    let mut yes = 0;
    let mut unknown = 0;
    for d in block::disks() {
        if boot_kind(d.kind()) {
            match d.stick() {
                StickMatch::Yes => yes += 1,
                StickMatch::Unknown => unknown += 1,
                StickMatch::No => {}
            }
        }
    }
    (yes, unknown)
}

fn utc_now() -> i64 {
    time::wall::realtime_ns().map_or(0, |n| (n / 1_000_000_000) as i64)
}
fn local_offset(utc: i64) -> i32 {
    time::wall::tz().offset_at(utc)
}
pub const CLOCK: Clock = Clock { now: utc_now, offset: local_offset };

pub(crate) fn is_listed(d: &Arc<Disk>) -> bool {
    block::disks().iter().any(|x| Arc::ptr_eq(x, d))
}

pub(crate) fn gate_for(d: &Arc<Disk>) -> Arc<StickGate> {
    let mut g = GATES.lock();
    g.retain(|(w, _)| w.strong_count() > 0);
    let me = Arc::downgrade(d);
    if let Some((_, gate)) = g.iter().find(|(w, _)| Weak::ptr_eq(w, &me)) {
        return gate.clone();
    }
    let gate = StickGate::new();
    g.push((me, gate.clone()));
    drop(g);
    d.add_gate(gate.clone());
    gate
}

static START: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// The disk LBA where the mounted stick's volume starts (0 for a superfloppy).
pub fn start_lba() -> u64 {
    START.load(Ordering::Relaxed)
}

/// Why the mounted stick is read-only (or was not mounted); None: read-write.
pub fn last_reason() -> Option<&'static str> {
    *LAST.lock()
}

/// Where the boot stick's write decision stands, for user space (`/sys/bitsos/stick`): `deciding` while a mount is
/// under way (the stick is read-only until its identity is decided, about 2 s after USB found it), then `rw`,
/// `ro [why]` or `none [why]`. settingsd waits quietly while it says `deciding`.
pub fn state_line() -> String {
    if MOUNTING.load(Ordering::Acquire) {
        return "deciding".into();
    }
    let word = match MOUNTED.lock().as_ref() {
        Some(m) if m.vol.writable() => return "rw".into(),
        Some(_) => "ro",
        None => "none",
    };
    match last_reason() {
        Some(why) => alloc::format!("{word} {why}"),
        None => word.into(),
    }
}

/// Waits (sleeping) up to `ms` for the boot stick to be mounted and the write decision made (USB enumerates
/// after the kernel starts; writing is decided once USB settled).
pub fn wait_mounted(ms: u64) -> Option<Arc<Volume>> {
    let end = ksync::now_ns().unwrap_or(0) + ms * 1_000_000;
    loop {
        if let Some(v) = volume()
            && !MOUNTING.load(Ordering::Acquire)
        {
            return Some(v);
        }
        if ksync::now_ns().unwrap_or(u64::MAX) >= end {
            return None;
        }
        retry_pending();
        sched::sleep_ns(20_000_000);
    }
}

struct Busy;
impl Drop for Busy {
    fn drop(&mut self) {
        MOUNTING.store(false, Ordering::Release);
    }
}

/// Mounts the boot stick `d` at `/boot` (read-write when every identity rule holds).
pub fn mount_stick(d: Arc<Disk>) -> Result<(), &'static str> {
    if MOUNTING.swap(true, Ordering::AcqRel) {
        return Err("a mount of the boot stick is under way");
    }
    let _busy = Busy;
    let r = mount_inner(d);
    *LAST.lock() = match r {
        Ok(rw) => rw,
        Err(e) => Some(e),
    };
    r.map(|_| ())
}

/// Waits until no disk came or went for 2 s (at most 30 s): a second stick plugged with the first is seen
/// before writing is allowed.
pub(crate) fn settle() {
    let now = || ksync::now_ns().unwrap_or(u64::MAX);
    let end = now().saturating_add(30_000_000_000);
    let (mut last, mut quiet) = (block::generation(), now());
    while now() < end {
        sched::sleep_ns(50_000_000);
        let g = block::generation();
        if g != last {
            last = g;
            quiet = now();
        } else if now().saturating_sub(quiet) >= 2_000_000_000 {
            return;
        }
    }
}

/// The stacked disk of the boot partition `name` of NVMe disk `d`: the driver registers a namespace's partitions
/// right after the namespace, and this runs on the mount thread from the namespace's registration.
fn part_disk(d: &Arc<Disk>, name: &str) -> Option<Arc<Disk>> {
    let end = ksync::now_ns().unwrap_or(0).saturating_add(30_000_000_000);
    loop {
        if let Some(p) = block::find(name) {
            return Some(p);
        }
        if !is_listed(d) || ksync::now_ns().unwrap_or(u64::MAX) >= end {
            return None;
        }
        sched::sleep_ns(20_000_000);
    }
}

/// Mounts read-only at once (the tree is readable while USB settles), then decides about writing.
fn mount_inner(d: Arc<Disk>) -> Result<Option<&'static str>, &'static str> {
    if MOUNTED.lock().is_some() {
        return Err("a boot stick is mounted already");
    }
    DECIDED.store(false, Ordering::Release);
    let identity = block::policy::stick_identity().ok_or("no boot stick identity")?;
    let block0 = identity.block0.ok_or("bitsboot could not read the stick's block 0")?;
    let scan = d.scan();
    let at = scan.firsts.iter().find(|(_, b)| *b == block0).map(|(lba, _)| *lba).ok_or("no partition start holds the boot volume")?;
    let blocks = d.dev_info().blocks;
    let sectors = if at == 0 { blocks } else { scan.parts.iter().find(|p| p.0 == at).map(|p| p.1).ok_or("the boot volume's partition is not listed")? };
    let nvme = d.kind() == DiskKind::Nvme;
    // On the NVMe the volume sits on its partition's own disk, whose writes pass the partition's port: the FAT gate
    // there is that partition's alone, never asked for nvme_data's.
    let (vd, start) = if nvme {
        let number = scan.parts.iter().find(|p| p.0 == at && at != 0).map(|p| p.3).ok_or("the boot volume on the NVMe is no partition")?;
        let part = part_disk(&d, &block::gpt::part_name(d.name(), number)).ok_or("the boot partition's disk did not appear")?;
        (part, 0)
    } else {
        (d.clone(), at)
    };
    let gate = gate_for(&vd);
    let dev = Arc::new(DiskDev::new(vd.clone(), start, sectors, Some(gate.clone())));
    let vol = Volume::mount(dev, Options { writable: false, stick: true, owner: (0, 0) }, CLOCK)?;
    let ns = vfs::root_ns();
    // UPD-4: with the running version's parts bound over their places (`binds`).
    match crate::binds::mount_boot(&vol, &ns, MOUNT) {
        // FS-13: the device as Linux names it (`mnt_devname`), so /proc/mounts shows /boot's real source; its label
        // and id under that name in /sys/class/block.
        Ok(m) => {
            let source = source_name(d.name(), at, &scan.parts);
            crate::media::publish(&source, &vol);
            m.sb.set_source(&source);
        }
        Err(e) => {
            klog::event!(Warn, "fat", "stick.mount_failed", disk = String::from(d.name()), errno = e);
            return Err("mounting /boot failed");
        }
    }
    START.store(start, Ordering::Relaxed);
    let w: alloc::sync::Weak<dyn vfs::writeback::Flush> = Arc::downgrade(&vol) as alloc::sync::Weak<dyn vfs::writeback::Flush>;
    if vfs::writeback::register_fs(w).is_err() {
        klog::event!(Warn, "fat", "stick.no_sync_hook"; "vfs::writeback::sync_all will not reach the stick's FSInfo and cache flush");
    }
    *MOUNTED.lock() = Some(Mounted { disk: String::from(vd.name()), dref: Arc::downgrade(&vd), whole: Arc::downgrade(&d), nvme, vol: vol.clone(), gate: gate.clone() });
    // The disk may have gone between the scan and the line above (its `unregistered` found nothing to undo):
    // block::unregister takes it off the list before it tells the listeners, so a check after the store
    // sees it.
    if !is_listed(&d) || !is_listed(&vd) {
        if let Some(m) = take_mounted(&d) {
            teardown(m);
        }
        return Err("the stick went away while it was mounted");
    }
    klog::event!(Info, "fat", "stick.mounted", disk = String::from(vd.name()), start_lba = at, sectors = sectors, nvme = nvme,
        cluster_bytes = vol.geo.cluster_bytes(), clusters = vol.geo.clusters,
        label = String::from_utf8_lossy(&vol.label_text()).into_owned(); "the boot stick is at /boot (read-only until its identity is decided)");
    settle();
    let volume_id = vol.peek(&[b"BITSOS2", b"STICK.ID"]).ok().flatten().and_then(|e| vol.peek_read(&e, 64).ok()).and_then(|t| parse_stick_id(&t));
    let (sticks, doubts) = boot_counts();
    let now = d.scan();
    let w = block::gpt::window::boot_esp;
    let facts = Facts {
        loader_id: identity.id,
        volume_id,
        label: vol.label_text(),
        sticks,
        doubts,
        // The NVMe namespace itself (its partition disk stays read-only until the boot window opens).
        device_read_only: d.device().info().read_only,
        table_clean: now.verdict() == block::table::Verdict::Clean,
        layout_ok: vol.geo.writable_layout(),
        nvme: nvme.then(|| w(&block::gpt::window::boot_keys(), &block::gpt::window::esp_key(), &block::gpt::window::BootDisk { armed: d.window(), named: d.named_esp(), total: d.dev_info().blocks, scan: &now }, at, sectors)),
    };
    let mut decision = verdict(&facts);
    if decision.is_ok() && vol.is_gone() {
        decision = Err("the stick went away while USB settled");
    }
    if decision.is_ok()
        && nvme
        && let Err(why) = d.open_boot_window(at, sectors)
    {
        decision = Err(why);
    }
    if decision.is_ok() {
        let g = &vol.geo;
        gate.arm(start + g.reserved, start + g.total, g.fsinfo.map(|s| start + s));
        // On the NVMe every layer below the gate must agree too (the partition's disk, its port, the controller).
        let below = if nvme && vd.write_policy().is_err() { Some("the boot partition's disk refuses writes") } else { None };
        if below.is_some() || !vol.allow_writes() {
            gate.disarm();
            if nvme {
                d.close_boot_window();
            }
            decision = Err(below.unwrap_or("writing was turned off meanwhile"));
        }
    }
    let free = vol.statfs().map(|s| s.2).unwrap_or(0);
    klog::event!(Info, "fat", "stick.decided", disk = String::from(vd.name()), nvme = nvme, rw = decision.is_ok(), sticks = sticks, doubts = doubts,
        free_clusters = free, reason = decision.err().unwrap_or("identity confirmed: writes below \\BITSOS2\\ only"));
    DECIDED.store(true, Ordering::Release);
    Ok(decision.err())
}

/// Takes the mount record of disk `d`, if the mounted volume lies on that disk (or on a partition of it).
fn take_mounted(d: &Arc<Disk>) -> Option<Mounted> {
    let me = Arc::downgrade(d);
    let mut m = MOUNTED.lock();
    match m.as_ref() {
        Some(x) if Weak::ptr_eq(&x.dref, &me) || Weak::ptr_eq(&x.whole, &me) => m.take(),
        _ => None,
    }
}

/// The stick went away: no more writes, every call EIO, `/boot` unmounted.
fn teardown(m: Mounted) {
    m.shut();
    m.vol.set_gone();
    crate::media::withdraw(&m.vol);
    let ns = vfs::root_ns();
    let r = crate::binds::umount_boot(&ns, MOUNT);
    klog::event!(Warn, "fat", "stick.gone", disk = m.disk, umount = r.err().unwrap_or(0); "the boot stick went away: /boot unmounted");
}

/// Mounts `d` on a thread of its own (it sleeps while USB settles); when no thread can be started, it is kept
/// for `retry_pending`.
fn start_mount(d: Arc<Disk>) {
    let disk = d.clone();
    let run = move || {
        if let Err(why) = mount_stick(disk.clone()) {
            klog::event!(Warn, "fat", "stick.not_mounted", disk = String::from(disk.name()), reason = why);
        }
    };
    if let Err(e) = sched::spawn("fat.mount", sched::Class::Normal, run) {
        klog::event!(Warn, "fat", "stick.spawn_failed", disk = String::from(d.name()), error = alloc::format!("{e:?}");
            "no thread for mounting the boot stick: tried again at the next disk event");
        *PENDING.lock() = Some(d);
    }
}

/// A mount whose thread could not be started, once more (if its disk is still listed and nothing is mounted).
fn retry_pending() {
    let Some(d) = PENDING.lock().take() else { return };
    if !is_listed(&d) || MOUNTED.lock().is_some() {
        return;
    }
    if MOUNTING.load(Ordering::Acquire) {
        // Another mount is under way: keep it for the next chance.
        *PENDING.lock() = Some(d);
        return;
    }
    start_mount(d);
}

/// The block layer's news about disks.
struct Listener;

impl block::DiskListener for Listener {
    fn registered(&self, d: &Arc<Disk>) {
        retry_pending();
        if !boot_kind(d.kind()) {
            return;
        }
        match d.stick() {
            StickMatch::Yes if MOUNTED.lock().is_none() => start_mount(d.clone()),
            // Any other USB stick goes below /media; an NVMe disk never.
            StickMatch::No if d.kind() == DiskKind::Usb => crate::media::plugged(d),
            StickMatch::No => {}
            _ => {
                // Another disk that is (or might be) the boot stick: writing stops until the next boot.
                if let Some(m) = MOUNTED.lock().as_ref()
                    && !Weak::ptr_eq(&m.whole, &Arc::downgrade(d))
                {
                    let was = m.vol.writable();
                    m.vol.set_read_only();
                    m.shut();
                    klog::event!(Warn, "fat", "stick.read_only", disk = m.disk.clone(), other = String::from(d.name()), was_writable = was;
                        "a second disk looks like the boot stick: /boot is read-only from now on");
                }
            }
        }
    }
    fn unregistered(&self, d: &Arc<Disk>) {
        let gone = take_mounted(d);
        let me = Arc::downgrade(d);
        GATES.lock().retain(|(w, _)| w.strong_count() > 0 && !Weak::ptr_eq(w, &me));
        {
            let mut p = PENDING.lock();
            if p.as_ref().is_some_and(|x| Arc::ptr_eq(x, d)) {
                *p = None;
            }
        }
        if let Some(m) = gone {
            teardown(m);
        }
        crate::media::gone(d);
        retry_pending();
    }
}

fn init() -> Result<(), &'static str> {
    block::add_listener(Arc::new(Listener));
    Ok(())
}
kreg::initcall!(kreg::Level::Service, "fat.stick", init);

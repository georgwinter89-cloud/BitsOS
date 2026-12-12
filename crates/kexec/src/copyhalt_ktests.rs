//! R-5's ktest of the order: the halt in `kexec.handover` comes before every initcall that could bind a disk or
//! mount /data (the verdicts themselves: host test `only_a_wrong_image_halts_the_start`, ktest
//! `rb.reload.copy_check`).

use alloc::vec::Vec;
use ktest::{TestResult, kassert, ktest};
use kreg::Level;

/// Initcall names of the disk and mount areas. One of these before `kexec.handover` must be on `DISK_EARLY`.
const DISK_AREAS: &[&str] = &["nvme", "block.", "ahci", "xhci", "usb", "msd", "scsi", "ext4", "fat.", "gpt", "crash.disk", "vfs"];
/// The ones that run before it and touch no disk: `nvme.crashdisk` only registers the panic writer's provider
/// (it looks for a controller when a panic writes), `block.boot_facts` only hands the block layer its CONFIG
/// switches and the stick's identity.
const DISK_EARLY: &[&str] = &["nvme.crashdisk", "block.boot_facts"];

/// Red if any disk-binding or /data-mounting initcall runs before kexec.handover.
/// The initcall is Subsys, no initcall has the Device level, the disk-area initcalls before it are the two that bind
/// nothing, and `ext4.data` (mounts /data) is later.
fn halt_order() -> TestResult {
    let all = kreg::INITCALLS.entries();
    let me = all.iter().find(|c| c.name == "kexec.handover").ok_or("kexec.handover is not registered")?;
    kassert!(me.level == Level::Subsys, "kexec.handover runs at {:?}, not Subsys", me.level);
    let device: Vec<&str> = all.iter().filter(|c| c.level == Level::Device).map(|c| c.name).collect();
    kassert!(device.is_empty(), "Device-level initcalls would run after the halt's level but are no longer checked: {device:?}");
    // `run_level`'s order: by level, then by name.
    let before = |c: &&kreg::InitCall| c.level < me.level || (c.level == me.level && c.name < me.name);
    let early: Vec<&str> = all.iter().filter(before).map(|c| c.name).filter(|n| DISK_AREAS.iter().any(|a| n.starts_with(a))).collect();
    let unknown: Vec<&&str> = early.iter().filter(|n| !DISK_EARLY.contains(n)).collect();
    kassert!(unknown.is_empty(), "initcalls of the disk areas run before the halt, check that they bind no disk: {unknown:?}");
    for n in DISK_EARLY {
        kassert!(early.contains(n), "{n} is no longer before kexec.handover: the list is stale");
    }
    let mount = all.iter().find(|c| c.name == "ext4.data").ok_or("ext4.data is not registered")?;
    kassert!(mount.level > me.level, "ext4.data (mounts /data) runs at {:?}, before the halt", mount.level);
    Ok(())
}
ktest!("rb.reload.halt_order", Safe, halt_order);

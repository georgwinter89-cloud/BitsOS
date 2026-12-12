//! Sticks (Georg 28.11.2026), in pk/98-sticks: a second USB disk with a FAT32 partition labelled "MEIN STICK"
//! (serial 1A2B-3C4D, a file gruss.txt on it) is mounted by the kernel at /media/MEIN STICK, the person's
//! (uid=1000,gid=1000) and writable (the scenario's CONFIG has usb_msd_write=on); its label and id are in
//! /sys/class/block/<dev>/; the drive map gives it E:; bitseject refuses anyone but the file view; the kernel's
//! eject refuses while a folder on it is in use, then unmounts, writes back and takes the disk off the system,
//! with a file written just before the eject on it. A second stick without a label is mounted at /media/USB-Stick
//! and pulled without ejecting (the scenario's QMP device_del): its mount, folder and /sys/class/block entry go.
//! The scenario checks the image afterwards (fsck.fat, the person's files on it).

use super::office::sh;
use super::{need, scratch, wait_for, MS, SEC};
use alloc::format;
use alloc::string::String;
use ktest::{TestResult, kassert, ktest};

const POINT: &str = "/media/MEIN STICK";
/// The second stick's folder: it has no label.
const PLAIN: &str = "/media/USB-Stick";
const LABEL: &str = "MEIN STICK";
const ID: &str = "1A2B-3C4D";
const LW: &str = "/bin/laufwerke";
const EJ: &str = "/bin/bitseject";
const SOCKET: &str = "/run/bitsos/eject.sock";

ktest!("ul.sticks", Run("pk/98-sticks"), sticks);
/// A USB stick is mounted at /media/<label> for the person with its label and id, bitseject refuses all but the file view,
/// the kernel's eject refuses while it is used and then keeps the last write, and a pulled stick leaves nothing behind.
fn sticks() -> TestResult {
    need(LW)?;
    need(EJ)?;
    let mounted = || sh("cat /proc/self/mountinfo", Some(1000), 30).is_ok_and(|t| t.contains(" /media/MEIN\\040STICK ") && t.contains(&format!(" {PLAIN} ")));
    kassert!(wait_for(60 * SEC, mounted), "{POINT} was not mounted:\n{}", sh("cat /proc/self/mountinfo", Some(1000), 30).unwrap_or_default());
    let info = sh("cat /proc/self/mountinfo", Some(1000), 30)?;
    let line = info.lines().find(|l| l.contains(" /media/MEIN\\040STICK ")).unwrap_or_default();
    kassert!(line.contains(" - vfat /dev/msd") && line.contains(" rw,uid=1000,gid=1000,fmask=0022,dmask=0022,"), "the stick's mount line: {line}");
    kassert!(!info.lines().any(|l| l.contains(" /media/BITSOS ")) && info.lines().filter(|l| l.contains(" /boot ")).count() == 1, "the boot stick is mounted at /boot only:\n{info}");
    let dev = line.split(" - vfat /dev/").nth(1).and_then(|r| r.split(' ').next()).unwrap_or_default();
    kassert!(dev.contains('p'), "the stick is mounted from its partition, not the whole disk: {dev}");
    // The kernel's label and id, as the person reads them.
    let facts = sh(&format!("cat /sys/class/block/{dev}/label /sys/class/block/{dev}/id"), Some(1000), 30)?;
    kassert!(facts == format!("{LABEL}\n{ID}\n"), "/sys/class/block/{dev}: {facts:?}");
    // The person's own: the folder, a file she writes, the file that was on the stick.
    let own = sh(&format!("stat -c '%u %g %a' '{POINT}'"), Some(1000), 30)?;
    kassert!(own == "1000 1000 755\n", "{POINT}: {own:?}");
    let rw = sh(&format!("echo 'von BitsOS geschrieben' > '{POINT}/bitsos.txt' && cat '{POINT}/bitsos.txt' '{POINT}/gruss.txt' && stat -c '%u' '{POINT}/bitsos.txt'"), Some(1000), 30)?;
    kassert!(rw == "von BitsOS geschrieben\nHallo vom Gastgeber\n1000\n", "write and read as uid 1000: {rw:?}");
    pulled(&info)?;
    letter()?;
    let disk = dev.split('p').next().unwrap_or(dev);
    let started = service()?;
    let r = eject(disk);
    if let Some(pid) = started {
        sh(&format!("kill {pid}"), Some(0), 30)?;
    }
    r
}

/// The stick without a label, pulled by the scenario without ejecting: its mount, its folder and its disk go.
fn pulled(info: &str) -> TestResult {
    let line = info.lines().find(|l| l.contains(&format!(" {PLAIN} "))).unwrap_or_default();
    let dev = line.split(" - vfat /dev/").nth(1).and_then(|r| r.split(' ').next()).unwrap_or_default();
    kassert!(!dev.is_empty() && line.contains("uid=1000,gid=1000"), "the stick without a label at {PLAIN}: {line:?}");
    let disk = dev.split('p').next().unwrap_or(dev);
    let left = format!(
        "left=''; if grep -q ' {PLAIN} ' /proc/self/mountinfo; then left=\"$left mounted\"; fi; if [ -e '{PLAIN}' ]; then left=\"$left folder\"; fi; if [ -e /sys/class/block/{dev} ]; then left=\"$left dev\"; fi; if [ -e /sys/class/block/{disk} ]; then left=\"$left disk\"; fi; echo \"left:$left\""
    );
    let before = sh(&left, Some(0), 30)?;
    kassert!(before == "left: mounted folder dev disk\n", "before the pull: {before:?}");
    klog::event!(Info, "ktest", "sticks_pull", point = PLAIN, disk = String::from(disk); "the scenario pulls this stick (QMP device_del)");
    let gone = || sh(&left, Some(0), 30).is_ok_and(|t| t == "left:\n");
    kassert!(wait_for(120 * SEC, gone), "after the pull (still there): {:?}", sh(&left, Some(0), 30).unwrap_or_default());
    Ok(())
}

/// The drive map gives the stick E: and its label (laufwerke as Wine's user, a scratch data area).
fn letter() -> TestResult {
    let d = scratch("sticks");
    let data = format!("{d}/data");
    sh(&format!("mkdir -p {data}/windows/drive_c {data}/windows/dosdevices && chown -R 1000:1000 {d}"), Some(0), 30)?;
    let out = sh(&format!("{LW} dosdevices --data {data} && {LW} map --data {data}"), Some(1000), 30);
    sh(&format!("rm -rf {d}"), Some(0), 30)?;
    let out = out?;
    kassert!(out.lines().any(|l| l == format!("E: {POINT}")), "the stick has no E: in the drive map:\n{out}");
    Ok(())
}

/// bitseject as init starts it; in a boot without the person's services the test starts one itself (its pid).
fn service() -> Result<Option<String>, String> {
    if sh(&format!("[ -S {SOCKET} ]"), Some(0), 30).is_ok() {
        return Ok(None);
    }
    let pid = sh(&format!("mkdir -p /run/bitsos && {{ {EJ} serve >/dev/null 2>&1 & echo $!; }}"), Some(0), 30)?;
    kassert!(wait_for(20 * SEC, || sh(&format!("[ -S {SOCKET} ]"), Some(0), 30).is_ok()), "{EJ} serve made no socket");
    Ok(Some(String::from(pid.trim())))
}

fn eject(disk: &str) -> TestResult {
    // Nobody but the file view: the person's shell, and root.
    for uid in [1000, 0] {
        let out = sh(&format!("{EJ} ask '{POINT}'; echo rc=$?"), Some(uid), 60)?;
        kassert!(out == "Nur die Dateiansicht darf Sticks auswerfen.\nrc=1\n", "bitseject asked by uid {uid}: {out:?}");
    }
    // The kernel's attribute: root only.
    let user = sh(&format!("if echo '{POINT}' > /sys/bitsos/eject 2>/dev/null; then echo wrote; else echo refused; fi"), Some(1000), 30)?;
    kassert!(user == "refused\n", "uid 1000 and /sys/bitsos/eject: {user:?}");
    // A shell whose folder is on the stick keeps it busy: refused, still mounted and writable.
    let busy = sh(&format!("cd '{POINT}' && if {{ echo '{POINT}' > /sys/bitsos/eject; }} 2>&1; then echo ejected; else echo refused; fi"), Some(0), 60)?;
    kassert!(busy.ends_with("refused\n") && busy.contains("busy"), "eject while in use: {busy:?}");
    sh(&format!("echo noch > '{POINT}/noch.txt' && rm '{POINT}/noch.txt'"), Some(1000), 30)?;
    // Free: written back, unmounted, the disk off the system.
    let lists = sh("cat /sys/bitsos/eject", Some(1000), 30)?;
    kassert!(lists.lines().any(|l| l == POINT), "the kernel's sticks: {lists:?}");
    // A file written right before: still in memory when the eject unmounts (the background write-back runs every
    // 5 s), so it reaches the stick only through the eject's hold and write-back after the unmount.
    sh(&format!("echo 'kurz vor dem Auswerfen' > '{POINT}/zuletzt.txt' && echo '{POINT}' > /sys/bitsos/eject"), Some(0), 120)?;
    let after = sh(&format!("if grep -q ' /media/MEIN\\\\040STICK ' /proc/self/mountinfo; then echo still-mounted; fi; if [ -e '{POINT}' ]; then echo dir-left; fi; if [ -e /sys/class/block/{disk} ]; then echo disk-listed; fi; cat /sys/bitsos/eject"), Some(0), 30)?;
    kassert!(after.trim().is_empty(), "after the eject (mounted, its folder, its disk, the kernel's sticks): {after:?}");
    klog::event!(Info, "ktest", "sticks_ejected", point = POINT; "the stick is ejected: the scenario checks its image");
    sched::sleep_ns(100 * MS);
    Ok(())
}

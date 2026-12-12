//! LW/IN (wave 52): the drive map's program `/bin/laufwerke` on V2's own kernel, as the wine launcher runs it (uid
//! 1000, before Wine starts). It reads V2's `/proc/self/mountinfo` whole (a line it cannot read is an error), opens
//! every folder from `/` through `/proc/self/fd/<n>/<name>` without following a link, takes the letters file's flock
//! and writes Wine's `dosdevices` links. A scratch data area on /tmp, no Wine: Wine itself is a program tree and
//! runs on hardware only (`ul.wine.console`).

use super::office::sh;
use super::{need, scratch};
use alloc::format;
use ktest::{TestResult, kassert, ktest};

const LW: &str = "/bin/laufwerke";

ktest!("ul.laufwerke.dosdevices", Safe, dosdevices);
fn dosdevices() -> TestResult {
    need(LW)?;
    let d = scratch("laufwerke");
    let (data, dd) = (format!("{d}/data"), format!("{d}/data/windows/dosdevices"));
    // A Windows folder as Wine's own first start leaves it: z: to the whole tree, a device guess d::, com1.
    sh(&format!("mkdir -p {data}/windows/drive_c {dd} && ln -s / {dd}/z: && ln -s /dev/sr0 {dd}/d:: && ln -s /dev/ttyS0 {dd}/com1 && chown -R 1000:1000 {d}"), Some(0), 30)?;
    let r = check(&d, &data, &dd);
    sh(&format!("rm -rf {d}"), Some(0), 30)?;
    r
}

fn check(d: &str, data: &str, dd: &str) -> TestResult {
    let out = sh(&format!("exec {LW} dosdevices --data {data}"), Some(1000), 30)?;
    kassert!(out.lines().any(|l| l == "made c: d:") && out.lines().any(|l| l.starts_with("removed ") && l.contains("z:") && l.contains("d::")), "{LW} dosdevices:\n{out}");
    let links = sh(&format!("cd {dd} && for e in *; do if [ -L \"$e\" ]; then echo \"$e $(readlink \"$e\")\"; else echo \"$e (no link)\"; fi; done"), Some(1000), 30)?;
    kassert!(links == format!("c: ../drive_c\ncom1 /dev/ttyS0\nd: {data}\n"), "dosdevices after the write:\n{links}");
    let own = sh(&format!("stat -c '%u' {dd}/c: {dd}/d: {data}/appdata/laufwerke/letters.lock"), Some(1000), 30)?;
    kassert!(own == "1000\n1000\n1000\n", "the links and the letters lock are uid 1000's: {own:?}");
    let again = sh(&format!("exec {LW} dosdevices --data {data}"), Some(1000), 30)?;
    kassert!(again.trim_end() == "unchanged c: d:", "a second run changes nothing:\n{again}");
    let map = sh(&format!("exec {LW} map --data {data}"), Some(1000), 30)?;
    kassert!(map.starts_with(&format!("C: {data}/windows/drive_c\nD: {data}\n")), "{LW} map (V2's own mount table read whole):\n{map}");
    // As root it refuses and changes nothing.
    let root = sh(&format!("if {LW} dosdevices --data {data} 2>{d}/err-root; then echo ran; fi; cat {d}/err-root"), Some(0), 30)?;
    kassert!(root.trim_end() == "laufwerke: läuft nie als root (der Windows-Ordner gehört Wines Benutzer)", "{LW} as root:\n{root}");
    // A link in place of a drive's folder: refused, nothing changed.
    sh(&format!("ln -s / {dd}/z: && mv {data}/windows/drive_c {d}/c-real && ln -s {d}/c-real {data}/windows/drive_c"), Some(1000), 30)?;
    let bad = sh(&format!("if {LW} dosdevices --data {data} 2>{d}/err-link; then echo ran; fi; cat {d}/err-link; [ -L {dd}/z: ] && echo z-kept"), Some(1000), 30)?;
    kassert!(bad.contains("über eine Verknüpfung erreicht") && bad.trim_end().ends_with("z-kept") && !bad.contains("ran"), "drive_c as a link:\n{bad}");
    Ok(())
}

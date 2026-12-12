//! `/sys/class/block/<dev>/{label,id}` of the boot volume as uid 1000 reads them: what blkid would report of the
//! mounted FAT volume (its label without the pad, "NO NAME" as none, its serial as `XXXX-XXXX`), under the device
//! name /boot's mount shows as its source. The sticks below /media get the same files (pk/98-sticks).

use alloc::format;
use alloc::string::String;
use ktest::kassert;
use vfs::inode::Cred;
use vfs::ops::Ctx;

fn read_as_person(ns: &vfs::MountNs, path: &str) -> Result<String, String> {
    let subject = policy::Subject { program: policy::ProgramId(1), pid: 0x7fff_0000, uid: 1000, tree: 0 };
    let user = Ctx { ns, root: ns.root_path(), cwd: ns.root_path(), cred: Cred { uid: 1000, gid: 1000 }, umask: 0o022, subject };
    let f = user.open(None, path.as_bytes(), vfs::abi::O_RDONLY, 0).map_err(|e| format!("open {path} as uid 1000: {e}"))?;
    let mut buf = [0u8; 128];
    let n = f.read(&mut buf).map_err(|e| format!("read {path}: {e}"))?;
    String::from_utf8(buf[..n].to_vec()).map_err(|_| format!("{path} is not UTF-8"))
}

/// The boot stick's FAT label and serial are in /sys/class/block/<dev>/{label,id} as blkid reads them, readable by the person.
fn boot_label() -> ktest::TestResult {
    use block::mounted::Facts;
    // USB enumerates after the kernel starts: the stick mounts a moment later (as fs.fat.mounted waits).
    let vol = fs_fat::stick::wait_mounted(40_000).ok_or_else(|| format!("no boot volume is mounted at /boot: {:?}", fs_fat::stick::last_reason()))?;
    let ns = vfs::root_ns();
    let source = ns.lookup_path(b"/boot", true).map_err(|e| format!("/boot: {e}"))?.mnt.source();
    let dev = source.strip_prefix("/dev/").ok_or_else(|| format!("/boot's source {source:?} names no device"))?;
    let label = read_as_person(&ns, &format!("/sys/class/block/{dev}/label"))?;
    let id = read_as_person(&ns, &format!("/sys/class/block/{dev}/id"))?;
    let want_label = fs_fat::blkid::label(&vol.label, &vol.geo.label);
    kassert!(label == format!("{}\n", want_label.clone().unwrap_or_default()), "label {label:?}, the volume says {want_label:?}");
    kassert!(want_label.as_deref().is_some_and(|l| !l.ends_with(' ') && l != "NO NAME"), "the boot volume's label {want_label:?}");
    let want_id = fs_fat::blkid::id(vol.geo.serial);
    kassert!(id == format!("{}\n", want_id.clone().unwrap_or_default()) && vol.id() == want_id, "id {id:?}, serial {:#x}", vol.geo.serial);
    // The class directory lists the device beside Linux's own files.
    let size = read_as_person(&ns, &format!("/sys/class/block/{dev}/size"))?;
    kassert!(size.trim().parse::<u64>().is_ok_and(|s| s > 0), "size {size:?}");
    kassert!(read_as_person(&ns, "/sys/class/block/nonexistent0/label").is_err(), "a device that does not exist has no label");
    Ok(())
}
ktest::ktest!("fs.fat.sys_label", Safe, boot_label);

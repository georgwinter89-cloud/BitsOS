//! FS_IOC_GETFLAGS (linux-7.3.1/fs/file_attr.c:313 `ioctl_getflags`; WN-1: Wine asks it of every directory it looks
//! into): a pipe has no inode flags (ENOTTY, as Linux's pipefs) and that answer is listed as a gap line in
//! `/proc/bitsos/syscalls`; on tmpfs 0 (Linux's shmem keeps the flags set through FS_IOC_SETFLAGS, V2's tmpfs takes
//! none); on an ext4 /data the inode's flags as the file system gives them, as an `unsigned int`, EFAULT for a bad
//! pointer.

use crate::ab6_ktests::T;
use crate::ioctl::FS_IOC_GETFLAGS;
use crate::wave_a_ktests::expect;
use alloc::format;
use alloc::string::String;
use ktest::{TestResult, kassert, ktest};
use uapi::errno::*;
use uapi::nr;

/// The count of the gap line for `cmd` in `/proc/bitsos/syscalls` (0 without one), read as a program would.
fn gap_count(cmd: u64) -> Result<u64, String> {
    let text = vfs::root_ns().read_file("/proc/bitsos/syscalls", 1 << 20).map_err(|e| format!("read /proc/bitsos/syscalls: {e:?}"))?;
    let text = String::from_utf8(text).map_err(|_| String::from("/proc/bitsos/syscalls is not UTF-8"))?;
    let head = format!("gap ioctl cmd={cmd:#x} ENOTTY count=");
    match text.lines().find_map(|l| l.strip_prefix(head.as_str())) {
        Some(n) => n.parse().map_err(|_| format!("bad gap line for {cmd:#x}: {n:?}")),
        None => Ok(0),
    }
}

ktest!("ab.ioctl.getflags", Safe, getflags_pipe);
fn getflags_pipe() -> TestResult {
    let mut t = T::new("ab-getflags-pipe")?;
    expect("pipe2", t.call(nr::PIPE2, &[t.a(0), 0]), 0)?;
    let fd = u64::from(u32::from_le_bytes(t.get(0, 4).try_into().map_err(|_| "pipe fds")?));
    let before = gap_count(FS_IOC_GETFLAGS)?;
    expect("FS_IOC_GETFLAGS on a pipe", t.call(nr::IOCTL, &[fd, FS_IOC_GETFLAGS, t.a(64)]), -ENOTTY)?;
    expect("FS_IOC_GETFLAGS on a pipe again", t.call(nr::IOCTL, &[fd, FS_IOC_GETFLAGS, t.a(64)]), -ENOTTY)?;
    let after = gap_count(FS_IOC_GETFLAGS)?;
    // Other programs may meet the same gap meanwhile: at least the two answers here.
    kassert!(after >= before + 2, "the gap line for FS_IOC_GETFLAGS: count {before} -> {after} (want +2)");
    Ok(())
}

ktest!("ab.ioctl.getflags_tmpfs", Safe, getflags_tmpfs);
fn getflags_tmpfs() -> TestResult {
    let ns = vfs::root_ns();
    let dir = "/tmp/ab-getflags";
    ns.mkdir_p(dir).map_err(|e| format!("{dir}: {e:?}"))?;
    let file = format!("{dir}/f");
    let _ = ns.remove(&file);
    ns.create_file_bytes(file.as_bytes(), 0o644, b"x").map_err(|e| format!("{file}: {e:?}"))?;
    let mut t = T::with("ab-getflags-tmpfs", 0, false)?;
    for (what, flags) in [(file.as_str(), 0u64), (dir, 0o200000)] {
        let f = ns.open_flags(what.as_bytes(), flags, 0).map_err(|e| format!("{what}: {e}"))?;
        kassert!(f.path.as_ref().is_some_and(|p| p.dentry.sb.fstype == "tmpfs"), "{what} is not on tmpfs");
        let fd = t.p.fds.install(f).map_err(|e| format!("{e}"))? as u64;
        t.put(64, &[0xAA; 8]);
        expect(&format!("FS_IOC_GETFLAGS on {what}"), t.call(nr::IOCTL, &[fd, FS_IOC_GETFLAGS, t.a(64)]), 0)?;
        let got = t.get(64, 8);
        kassert!(got[..4] == [0; 4] && got[4..] == [0xAA; 4], "{what}'s flags: wrote {got:02x?}, want 0 as 4 bytes");
    }
    let _ = ns.remove(&file);
    Ok(())
}

ktest!("ab.ioctl.getflags_ext4", Run("fs/50-data"), getflags_ext4);
fn getflags_ext4() -> TestResult {
    let ns = vfs::root_ns();
    let Some(data) = crate::fsfreeze_ktests::ext4_data(&ns) else {
        return ktest::fail("no ext4 /data in this boot");
    };
    let want = data.sb.ops.as_ref().and_then(|o| o.fileattr_flags(&data.inode)).ok_or("ext4 gives no inode flags")?.map_err(|e| format!("ext4: {e}"))?;
    let mut t = T::with("ab-getflags-ext4", 0, false)?;
    let f = ns.open_flags(b"/data", 0o200000, 0).map_err(|e| format!("/data: {e}"))?;
    let fd = t.p.fds.install(f).map_err(|e| format!("{e}"))? as u64;
    t.put(64, &[0xAA; 8]);
    expect("FS_IOC_GETFLAGS on /data", t.call(nr::IOCTL, &[fd, FS_IOC_GETFLAGS, t.a(64)]), 0)?;
    let got = t.get(64, 8);
    kassert!(got[..4] == want.to_le_bytes() && got[4..] == [0xAA; 4], "/data's flags: wrote {got:02x?}, want {want:#x} as 4 bytes");
    expect("FS_IOC_GETFLAGS to a bad pointer", t.call(nr::IOCTL, &[fd, FS_IOC_GETFLAGS, 0x10]), -EFAULT)?;
    Ok(())
}

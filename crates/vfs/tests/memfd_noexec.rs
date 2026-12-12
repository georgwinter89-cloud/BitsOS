//! FS-10: `vm.memfd_noexec` (linux-7.3.1/kernel/pid_sysctl.h:8, mm/memfd.c:345 `check_sysctl_memfd_noexec`).
//! Its own test binary: the value is system-wide and would change what the unit tests' memfds get.

use std::cell::RefCell;
use std::sync::Arc;
use uapi::errno::*;
use vfs::memfd::*;
use vfs::sys::{call, Sys};
use vfs::{Cred, FdTable, MountNs};

mod common;

use common::Mem;

#[test]
fn noexec_scope_decides_the_default_and_can_require_noexec() {
    let ns = Arc::new(MountNs::new_empty());
    let fds = FdTable::new();
    let mem = Mem(RefCell::new(Vec::new()));
    let s = Sys { mem: &mem, fds: &fds, fs: &vfs::FsState::new(), ns: &ns, cred: Cred { uid: 1000, gid: 1000 }, subject: policy::Subject::KERNEL };
    let make = |flags: u32| call(&s, 319, [mem.put(b"scope"), flags as u64, 0, 0, 0, 0]);
    let seals = |fd: i64| call(&s, 72, [fd as u64, F_GET_SEALS, 0, 0, 0, 0]);
    assert_eq!(noexec_scope(), 0);
    let fd = make(0);
    assert_eq!(seals(fd), F_SEAL_SEAL as i64, "scope 0: executable by default");
    assert_eq!(set_noexec_scope(1), Ok(()));
    let fd = make(0);
    assert_eq!(seals(fd), F_SEAL_EXEC as i64, "scope 1: MFD_NOEXEC_SEAL by default");
    let fd = make(MFD_EXEC);
    assert_eq!(seals(fd), F_SEAL_SEAL as i64, "asking for MFD_EXEC still works at 1");
    assert_eq!(set_noexec_scope(2), Ok(()));
    assert_eq!(make(MFD_EXEC), -EACCES);
    let fd = make(MFD_ALLOW_SEALING);
    assert_eq!(seals(fd), F_SEAL_EXEC as i64, "without either flag scope 2 picks MFD_NOEXEC_SEAL, which passes");
    assert!(make(MFD_NOEXEC_SEAL) >= 0);
    assert_eq!(set_noexec_scope(3), Err(EINVAL));
    assert_eq!(set_noexec_scope(0), Ok(()));
    assert!(make(MFD_EXEC) >= 0);
}

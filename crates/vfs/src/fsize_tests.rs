//! RV-8 host tests: RLIMIT_FSIZE through the file syscalls with a caller whose limit is 10 bytes. Writes are cut
//! at the limit, a write at or past it is EFBIG with SIGXFSZ (O_APPEND and RWF_APPEND at the end), truncate,
//! ftruncate and fallocate may not grow past it (a mode the file system refuses is EOPNOTSUPP first),
//! copy_file_range and sendfile are cut too; a pipe is not bounded and nothing to write is never refused
//! (`generic_write_checks_count`).

extern crate std;

use crate::abi::{O_APPEND, O_CREAT, O_RDWR};
use crate::cases_test::{program_view, Mem, SUBJECT, USER};
use crate::fd::FdTable;
use crate::mount_ns::MountNs;
use crate::sys::{self, Sys, UserMem};
use crate::Errno;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::Cell;
use uapi::errno::*;

const LIMIT: u64 = 10;

/// The test's caller: memory as `Mem`, an RLIMIT_FSIZE of `LIMIT`, and a count of the SIGXFSZ it was sent.
struct Caller {
    m: Mem,
    sigs: Cell<u32>,
}

impl UserMem for Caller {
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
        self.m.read(addr, buf)
    }
    fn write(&self, addr: u64, data: &[u8]) -> bool {
        self.m.write(addr, data)
    }
    fn read_cstr(&self, addr: u64, max: usize) -> Result<Vec<u8>, Errno> {
        self.m.read_cstr(addr, max)
    }
    fn fsize_limit(&self) -> u64 {
        LIMIT
    }
    fn fsize_exceeded(&self) {
        self.sigs.set(self.sigs.get() + 1);
    }
}

fn sys_for<'a>(mem: &'a Caller, fds: &'a FdTable, ns: &'a Arc<MountNs>) -> Sys<'a> {
    Sys { mem, fds, fs: alloc::boxed::Box::leak(alloc::boxed::Box::new(crate::fd::FsState::new())), ns, cred: USER, subject: SUBJECT }
}

fn open(s: &Sys<'_>, c: &Caller, path: &[u8], flags: u64) -> u64 {
    let fd = sys::call(s, 2, [c.m.cstr(path), O_CREAT | O_RDWR | flags, 0o644, 0, 0, 0]);
    assert!(fd >= 0, "open {fd}");
    fd as u64
}

/// The call's result and the signals it sent.
fn sent(c: &Caller, r: i64) -> (i64, u32) {
    let n = c.sigs.replace(0);
    (r, n)
}

/// write, pwrite64, writev, pwritev(2) and O_APPEND are cut at RLIMIT_FSIZE; one at the limit is EFBIG with SIGXFSZ.
#[test]
fn writes_stop_at_the_limit() {
    let (ns, fds) = program_view();
    let c = Caller { m: Mem::new(), sigs: Cell::new(0) };
    let s = sys_for(&c, &fds, &ns);
    let fd = open(&s, &c, b"/tmp/fsize-w", 0);
    let data = c.m.alloc(b"0123456789abcdef");
    assert_eq!(sent(&c, sys::call(&s, 1, [fd, data, 4, 0, 0, 0])), (4, 0));
    assert_eq!(sent(&c, sys::call(&s, 1, [fd, data, 16, 0, 0, 0])), (6, 0), "cut at the limit, no signal");
    assert_eq!(sent(&c, sys::call(&s, 1, [fd, data, 1, 0, 0, 0])), (-EFBIG, 1), "at the limit");
    assert_eq!(sent(&c, sys::call(&s, 1, [fd, data, 0, 0, 0, 0])), (0, 0), "nothing to write");
    assert_eq!(sent(&c, sys::call(&s, 18, [fd, data, 5, 8, 0, 0])), (2, 0), "pwrite64 crossing it");
    assert_eq!(sent(&c, sys::call(&s, 18, [fd, data, 5, 20, 0, 0])), (-EFBIG, 1), "pwrite64 past it");
    let iov = c.m.alloc(&[data.to_le_bytes(), 3u64.to_le_bytes(), data.to_le_bytes(), 9u64.to_le_bytes()].concat());
    assert_eq!(sys::call(&s, 8, [fd, 2, 0, 0, 0, 0]), 2);
    assert_eq!(sent(&c, sys::call(&s, 20, [fd, iov, 2, 0, 0, 0])), (8, 0), "writev cut");
    assert_eq!(sent(&c, sys::call(&s, 296, [fd, iov, 2, 12, 0, 0])), (-EFBIG, 1), "pwritev past it");
    assert_eq!(sent(&c, sys::call(&s, 328, [fd, iov, 2, 0, 0, 0x10])), (-EFBIG, 1), "pwritev2 RWF_APPEND at the end");
    // O_APPEND: checked at the end, wherever the position is.
    let ap = open(&s, &c, b"/tmp/fsize-w", O_APPEND);
    assert_eq!(sent(&c, sys::call(&s, 1, [ap, data, 1, 0, 0, 0])), (-EFBIG, 1), "O_APPEND at the end");
    assert_eq!(sent(&c, sys::call(&s, 18, [ap, data, 1, 0, 0, 0])), (-EFBIG, 1), "pwrite64 on O_APPEND goes to the end");
    // A pipe has no size: not bounded.
    let pfd = c.m.alloc_zero(8);
    assert_eq!(sys::call(&s, 293, [pfd, 0, 0, 0, 0, 0]), 0);
    let w = u32::from_le_bytes(c.m.get(pfd + 4, 4).try_into().unwrap()) as u64;
    assert_eq!(sent(&c, sys::call(&s, 1, [w, data, 16, 0, 0, 0])), (16, 0), "a pipe");
}

/// truncate, ftruncate and fallocate past RLIMIT_FSIZE are EFBIG with SIGXFSZ; a shrink, a hole punch and an unsupported mode are not.
#[test]
fn growing_stops_at_the_limit() {
    let (ns, fds) = program_view();
    let c = Caller { m: Mem::new(), sigs: Cell::new(0) };
    let s = sys_for(&c, &fds, &ns);
    let path = c.m.cstr(b"/tmp/fsize-t");
    let fd = open(&s, &c, b"/tmp/fsize-t", 0);
    assert_eq!(sent(&c, sys::call(&s, 77, [fd, 10, 0, 0, 0, 0])), (0, 0), "ftruncate to the limit");
    assert_eq!(sent(&c, sys::call(&s, 77, [fd, 11, 0, 0, 0, 0])), (-EFBIG, 1), "ftruncate past it");
    assert_eq!(sent(&c, sys::call(&s, 76, [path, 11, 0, 0, 0, 0])), (-EFBIG, 1), "truncate past it");
    assert_eq!(sent(&c, sys::call(&s, 76, [path, 3, 0, 0, 0, 0])), (0, 0), "a shrink");
    // tmpfs asks with FALLOC_FL_KEEP_SIZE too, not for a hole punch.
    assert_eq!(sent(&c, sys::call(&s, 285, [fd, 0, 0, 20, 0, 0])), (-EFBIG, 1), "fallocate past it");
    assert_eq!(sent(&c, sys::call(&s, 285, [fd, 1, 0, 20, 0, 0])), (-EFBIG, 1), "fallocate KEEP_SIZE past it");
    assert_eq!(sent(&c, sys::call(&s, 285, [fd, 3, 0, 20, 0, 0])), (0, 0), "a hole punch");
    // A mode the file system refuses is refused first: EOPNOTSUPP, no signal (shmem_fallocate, fat_fallocate).
    let zero_range = crate::abi::FALLOC_FL_ZERO_RANGE as u64;
    assert_eq!(sent(&c, sys::call(&s, 285, [fd, zero_range, 0, 20, 0, 0])), (-EOPNOTSUPP, 0), "ZERO_RANGE past it");
    assert_eq!(sent(&c, sys::call(&s, 285, [fd, 0, 0, 10, 0, 0])), (0, 0), "fallocate to the limit");
}

/// copy_file_range and sendfile are cut at RLIMIT_FSIZE, then EFBIG with SIGXFSZ; at the input's end nothing is signalled.
#[test]
fn copies_stop_at_the_limit() {
    let (ns, fds) = program_view();
    let c = Caller { m: Mem::new(), sigs: Cell::new(0) };
    let s = sys_for(&c, &fds, &ns);
    let src = open(&s, &c, b"/tmp/fsize-src", 0);
    // The source is written by the kernel (no limit), 16 bytes.
    let (ns2, fds2) = (ns.clone(), FdTable::new());
    let m2 = Mem::new();
    let plain = Sys { mem: &m2, fds: &fds2, fs: alloc::boxed::Box::leak(alloc::boxed::Box::new(crate::fd::FsState::new())), ns: &ns2, cred: USER, subject: SUBJECT };
    let k = sys::call(&plain, 2, [m2.cstr(b"/tmp/fsize-src"), O_RDWR, 0, 0, 0, 0]);
    assert_eq!(sys::call(&plain, 1, [k as u64, m2.alloc(b"0123456789abcdef"), 16, 0, 0, 0]), 16);
    let dst = open(&s, &c, b"/tmp/fsize-dst", 0);
    let off = c.m.alloc(&0u64.to_le_bytes());
    assert_eq!(sent(&c, sys::call(&s, 326, [src, off, dst, 0, 16, 0])), (10, 0), "copy_file_range cut");
    assert_eq!(sent(&c, sys::call(&s, 326, [src, 0, dst, 0, 1, 0])), (-EFBIG, 1), "copy_file_range at the limit");
    let out = open(&s, &c, b"/tmp/fsize-snd", 0);
    assert_eq!(sys::call(&s, 8, [src, 0, 0, 0, 0, 0]), 0);
    // sendfile checks what it read, as splice's write loop: the rest after the cut is one more write at the
    // limit, which signals; at the end of the input nothing is written and nothing checked.
    assert_eq!(sent(&c, sys::call(&s, 40, [out, src, 0, 16, 0, 0])), (10, 1), "sendfile cut");
    assert_eq!(sent(&c, sys::call(&s, 40, [out, src, 0, 1, 0, 0])), (-EFBIG, 1), "sendfile at the limit");
    assert_eq!(sys::call(&s, 8, [src, 16, 0, 0, 0, 0]), 16);
    assert_eq!(sent(&c, sys::call(&s, 40, [out, src, 0, 16, 0, 0])), (0, 0), "sendfile at the input's end");
}

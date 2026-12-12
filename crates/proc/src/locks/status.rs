//! /proc/locks and the `lock:` lines of /proc/<pid>/fdinfo/<fd> (linux-7.3.1/fs/locks.c `lock_get_status`
//! :2921, `locks_show` :3016, `show_fd_locks` :3080), from a snapshot of the lock table.
//!
//! One difference from Linux, named: Linux lists the locks per CPU (`file_lock_list`, newest first within each
//! CPU, the CPUs in turn); V2 keeps no per-CPU lists and shows every lock newest first, which is Linux's order
//! when all locks were set on one CPU. The pid namespace is the reader's (Linux: the proc mount's, which is the
//! reader's for a process that mounted its own /proc).

use super::blocked::Kind;
use super::LockType;
use alloc::format;
use alloc::string::String;

/// One lock or request as a status line shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) kind: Kind,
    pub(super) typ: LockType,
    /// In the initial pid namespace; -1 for OFD.
    pub(super) pid: i32,
    /// `st_dev` as fstat shows it and the inode number.
    pub(super) dev: u64,
    pub(super) ino: u64,
    pub(super) start: i64,
    pub(super) end: i64,
}

impl Row {
    /// The row of a lock or request on the file `st_dev` `dev`, inode `ino`.
    pub(super) fn new(kind: Kind, typ: LockType, pid: i32, (dev, ino): (u64, u64), (start, end): (i64, i64)) -> Row {
        Row { kind, typ, pid, dev, ino, start, end }
    }
}

/// `locks_translate_pid`: OFD -1, a pid not above 0 as it is, else the reader's number for it (0: not visible).
pub(super) fn shown_pid(r: &Row, translate: &dyn Fn(u32) -> u32) -> i32 {
    if r.kind == Kind::Ofd {
        return -1;
    }
    if r.pid <= 0 { r.pid } else { translate(r.pid as u32) as i32 }
}

/// `lock_get_status`: one line; `level` > 0 for a waiting request under its blocker ("-> ", indented one space
/// per level more).
pub(super) fn status(out: &mut String, id: u64, level: usize, r: &Row, pid: i32) {
    out.push_str(&format!("{id}: "));
    if level > 0 {
        out.push_str(&format!("{:>w$}", "-> ", w = level - 1 + 3));
    }
    out.push_str(match r.kind {
        Kind::Posix => "POSIX  ADVISORY  ",
        Kind::Ofd => "OFDLCK ADVISORY  ",
        Kind::Flock => "FLOCK  ADVISORY  ",
    });
    out.push_str(match r.typ {
        LockType::Write => "WRITE ",
        LockType::Read => "READ ",
        LockType::Unlock => "UNLCK ",
    });
    out.push_str(&format!("{pid} {:02x}:{:02x}:{} ", vfs::abi::dev_major(r.dev), vfs::abi::dev_minor(r.dev), r.ino));
    out.push_str(&match r.kind {
        Kind::Flock => String::from("0 EOF\n"),
        _ if r.end == super::OFFSET_MAX => format!("{} EOF\n", r.start),
        _ => format!("{} {}\n", r.start, r.end),
    });
}

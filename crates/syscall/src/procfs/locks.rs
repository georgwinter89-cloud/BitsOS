//! W53 FS: `/proc/locks` (linux-7.3.1/fs/locks.c `proc_locks_init` :3133, mode 0444): the lock table's lines,
//! pids as the reader's pid namespace numbers them. Linux numbers them in the pid namespace of the proc mount
//! (`proc_pid_ns` of its super block); a `procfile!` does not know its instance, and the reader's namespace is
//! the mount's for a program that mounted its own /proc (bwrap's `--proc`), differs for one that reads the
//! /proc of the namespace above it.

use alloc::string::String;

/// A pid of the initial namespace as the reading process numbers it (a kernel reader: as it is).
fn reader_pid(pid: u32) -> u32 {
    proc::current().map_or(pid, |p| p.vnr(pid))
}

fn render() -> String {
    proc::locks::proc_locks(&reader_pid)
}

vfs::procfile!("/proc/locks", render);

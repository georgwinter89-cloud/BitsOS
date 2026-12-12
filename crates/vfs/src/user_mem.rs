//! The calling program as a file syscall sees it (`UserMem`): its memory, its signals and its limits. Split from
//! `sys` (the syscalls themselves).

use crate::Errno;
use alloc::vec::Vec;

/// The calling program's memory.
pub trait UserMem {
    /// Copies from user memory; false on a fault.
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool;
    /// Copies to user memory; false on a fault.
    fn write(&self, addr: u64, data: &[u8]) -> bool;
    /// A NUL-terminated string of fewer than `max` bytes: EFAULT, or ENAMETOOLONG without a NUL in `max`.
    fn read_cstr(&self, addr: u64, max: usize) -> Result<Vec<u8>, Errno>;
    /// PF-4: whether `write_page` copies straight from the page-cache frame to the program (then reads copy
    /// page by page with no buffer); false (the default): reads gather pages into one buffer per user copy.
    fn direct_page_copy(&self) -> bool {
        false
    }
    /// PF-4: copies the `n` bytes of the cache page `page` from `off` (inside the page) to user memory at
    /// `addr`; returns the bytes that reached it, fewer only on a fault: then exactly the bytes before the first
    /// user page that faulted (Linux's short `copy_to_user`). Used when `direct_page_copy`; the default goes
    /// through a stack buffer and `write` (the kernel's `vfs-sys::ProcMem` copies from the frame itself, PF-6).
    fn write_page(&self, addr: u64, page: &crate::pagecache::CachePage, off: usize, n: usize) -> usize {
        crate::sys_page::through_stack(self, addr, page, off, n)
    }
    /// PF-5: whether `write_page_nofault` copies (then a read with `direct_page_copy` copies cached pages to the
    /// program inside a lockless read section); false (the default): such reads take the locked path.
    fn nofault_page_copy(&self) -> bool {
        false
    }
    /// PF-5: `write_page` (`page` None: `n` zero bytes) without handling a fault: it runs inside a read section
    /// (no sleep), so a user page that is not present and writable ends the copy (Linux's
    /// `copy_to_user_nofault` under `pagefault_disable`). Returns the bytes copied, exactly those before the
    /// first user page it could not write; the read goes on from there on the locked path, which may fault.
    fn write_page_nofault(&self, _addr: u64, _page: Option<&crate::pagecache::CachePage>, _off: usize, _n: usize) -> usize {
        0
    }
    /// PF-4: `n` (at most a page) zero bytes to user memory at `addr` (a hole of a tmpfs file), counted as
    /// `write_page` counts.
    fn write_zeros(&self, addr: u64, n: usize) -> usize {
        crate::sys_page::write_counted(self, addr, &crate::sys_page::ZEROS[..n.min(crate::frame::PAGE)])
    }
    /// FS-4: whether the calling program is being ended (a kill; Linux `fatal_signal_pending`): poll/select/epoll
    /// waits end with EINTR, an epoll harvest too. The caller's process, also when a kernel thread makes the call
    /// for it (ktests).
    fn interrupted(&self) -> bool {
        crate::dentry::interrupted()
    }
    /// The open file's status flags (Linux `file->f_flags`) for a device ioctl, so O_NONBLOCK set with F_SETFL or
    /// FIONBIO reaches it (SN-4 CR 1); None where the caller has no open file (host tests, plain syscalls).
    fn file_status(&self) -> Option<u64> {
        None
    }
    /// FS-4: whether a signal waits for its handler (Linux `signal_pending`): a wait that found no event ends
    /// with EINTR (events first). The default (no process behind the call: host tests) says no; vfs-sys
    /// answers for the calling thread.
    fn signal_pending(&self) -> bool {
        false
    }
    /// FS-4: sets the calling thread's temporary signal mask (`set_user_sigmask`; SIGKILL/SIGSTOP stay
    /// deliverable) and acts on a pending signal it unblocks whose default ends the program. Returns the mask
    /// before and the mask now in place, None without signal state (host tests).
    fn set_sigmask(&self, _mask: u64) -> Option<(u64, u64)> {
        None
    }
    /// FS-4: `restore_saved_sigmask_unless(interrupted)`: puts `old` back, but only while `temp` (what
    /// `set_sigmask` put in place) is still the mask. `interrupted`: the call ends with EINTR for a signal; Linux
    /// then keeps `temp` until the handler ran (AB-6's saved mask); without that hand-over the mask goes back now.
    fn restore_sigmask(&self, _old: u64, _temp: u64, _interrupted: bool) {}
    /// RV-8: the calling program's RLIMIT_FSIZE (`fsize`); no process behind the call (host tests, the kernel): none.
    fn fsize_limit(&self) -> u64 {
        uapi::ab::rlimit::RLIM_INFINITY
    }
    /// RV-8: the calling thread wrote at or grew a file past its RLIMIT_FSIZE: SIGXFSZ (`send_sig`).
    fn fsize_exceeded(&self) {}
}

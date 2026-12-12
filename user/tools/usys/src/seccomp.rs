//! RV-8: a seccomp filter for the calling thread and every thread it starts afterwards (ctxd's extract worker,
//! bitsinstall):
//! PR_SET_NO_NEW_PRIVS, then seccomp(SECCOMP_SET_MODE_FILTER) with a classic BPF program
//! (linux-7.3.1/kernel/seccomp.c:1997, include/uapi/linux/filter.h for `struct sock_filter` / `sock_fprog`).

use super::{SysResult, ints, raw, ret};

const PR_SET_NO_NEW_PRIVS: usize = 38;
const SECCOMP_SET_MODE_FILTER: usize = 1;
/// syscall_64.tbl 317 (`uapi::nr` does not name it).
const NR_SECCOMP: usize = 317;

#[repr(C)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

/// Installs `prog` (code, jt, jf, k per instruction; at most 4096, the kernel checks the rest).
pub fn set_filter(prog: &[(u16, u8, u8, u32)]) -> SysResult {
    ints(super::nr::PRCTL, &[PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0])?;
    let insns: Vec<SockFilter> = prog.iter().map(|&(code, jt, jf, k)| SockFilter { code, jt, jf, k }).collect();
    let len = u16::try_from(insns.len()).map_err(|_| super::EINVAL)?;
    let fprog = SockFprog { len, filter: insns.as_ptr() };
    // SAFETY: seccomp reads `fprog` and the `insns` array it points to during the call (the kernel copies the
    // program); both live until it returns. It writes no user memory and changes no mapping.
    ret(unsafe { raw(NR_SECCOMP, [SECCOMP_SET_MODE_FILTER, 0, &fprog as *const SockFprog as usize, 0, 0, 0]) })
}

//! RV-8: the seccomp program the extract worker runs under once its limits are set (classic BPF,
//! linux-7.3.1/kernel/seccomp.c's rules, SX-1 on V2; the shared parts are `seccompbpf`'s). A hostile file that
//! takes over a parser finds no network (every socket call EPERM), cannot start a program (execve, fork: the
//! process ends) and cannot write a file: open/openat only read-only (a write mode, O_CREAT or O_TRUNC is EPERM),
//! no removal, renaming, linking, truncation or attribute change (all EPERM), and RLIMIT_FSIZE 0 stops a write
//! through any descriptor it was given. The allowed calls are what glibc (CachyOS, strace of the fixtures) and
//! static musl (V2) need for memory, the watch thread, reading the request's file and /proc/self/stat, the CPU
//! budget (prlimit64 of itself only) and the answer on stdout.

use seccompbpf::{Insn, RET_ALLOW, RET_ERRNO, RET_KILL_PROCESS, answer, answer_by_flags, answer_by_value, ret};

const EPERM: u32 = 1;
const NR_OPEN: u32 = 2;
const NR_PRCTL: u32 = 157;
const NR_OPENAT: u32 = 257;
const NR_PRLIMIT64: u32 = 302;
/// O_WRONLY | O_RDWR | O_CREAT | O_TRUNC (O_TMPFILE needs a write mode too).
const WRITE_FLAGS: u32 = 0o1 | 0o2 | 0o100 | 0o1000;
/// PR_SET_NAME, PR_GET_NAME (the watch thread's name).
const PRCTL_NAMES: &[u32] = &[15, 16];

/// Calls the worker makes after its limits (x86-64 numbers).
pub const ALLOWED: &[u32] = &[
    0,   // read
    1,   // write (stdout; RLIMIT_FSIZE 0 for files)
    3,   // close
    4,   // stat
    5,   // fstat
    6,   // lstat
    7,   // poll
    8,   // lseek
    9,   // mmap
    10,  // mprotect
    11,  // munmap
    12,  // brk
    13,  // rt_sigaction
    14,  // rt_sigprocmask
    15,  // rt_sigreturn
    17,  // pread64
    19,  // readv
    20,  // writev
    24,  // sched_yield
    25,  // mremap
    28,  // madvise
    35,  // nanosleep
    39,  // getpid
    60,  // exit
    72,  // fcntl
    97,  // getrlimit
    110, // getppid
    131, // sigaltstack
    160, // setrlimit (its own CPU budget)
    186, // gettid
    202, // futex
    204, // sched_getaffinity
    218, // set_tid_address
    219, // restart_syscall
    228, // clock_gettime
    229, // clock_getres
    230, // clock_nanosleep
    231, // exit_group
    262, // newfstatat
    271, // ppoll
    273, // set_robust_list
    318, // getrandom
    332, // statx
    334, // rseq
];

/// Calls that end the process: starting a program, tracing, another process's memory.
pub const KILLED: &[u32] = &[
    57,  // fork
    58,  // vfork
    59,  // execve
    101, // ptrace
    310, // process_vm_readv
    311, // process_vm_writev
    322, // execveat
];

/// The program, in order.
pub fn program() -> Vec<Insn> {
    let mut p = seccompbpf::start();
    answer(&mut p, KILLED, RET_KILL_PROCESS);
    answer(&mut p, ALLOWED, RET_ALLOW);
    answer_by_flags(&mut p, NR_OPEN, 1, WRITE_FLAGS, RET_ERRNO | EPERM, RET_ALLOW);
    answer_by_flags(&mut p, NR_OPENAT, 2, WRITE_FLAGS, RET_ERRNO | EPERM, RET_ALLOW);
    answer_by_value(&mut p, NR_PRLIMIT64, 0, &[0], RET_ALLOW, RET_ERRNO | EPERM);
    answer_by_value(&mut p, NR_PRCTL, 0, PRCTL_NAMES, RET_ALLOW, RET_ERRNO | EPERM);
    p.push(ret(RET_ERRNO | EPERM));
    p
}

/// Puts the calling thread (and the threads it starts afterwards) under `program`.
pub fn install() -> Result<(), String> {
    let prog: Vec<(u16, u8, u8, u32)> = program().iter().map(|i| (i.code, i.jt, i.jf, i.k)).collect();
    usys::seccomp::set_filter(&prog).map(drop).map_err(|e| format!("seccomp: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use seccompbpf::{AUDIT_ARCH_X86_64, NR_CLONE, verdict_args};

    fn v(nr: u32, args: [u64; 6]) -> u32 {
        verdict_args(&program(), AUDIT_ARCH_X86_64, nr, args)
    }

    /// The extract worker's filter allows reading and refuses file writes, the network and starting programs.
    #[test]
    fn verdicts() {
        let p = program();
        assert!(p.len() <= 4096, "BPF_MAXINSNS");
        assert!(seccompbpf::jumps_inside(&p), "every jump lands inside the program");
        assert!(ALLOWED.iter().all(|n| !KILLED.contains(n)));
        let deny = RET_ERRNO | EPERM;
        // Reading: open and openat read-only (O_CLOEXEC, O_DIRECTORY do not matter), read, mmap, futex.
        assert_eq!(v(NR_OPENAT, [-100i64 as u64, 0, 0o2000000, 0, 0, 0]), RET_ALLOW, "openat O_RDONLY|O_CLOEXEC");
        assert_eq!(v(NR_OPENAT, [-100i64 as u64, 0, 0o200000, 0, 0, 0]), RET_ALLOW, "openat O_DIRECTORY");
        assert_eq!(v(NR_OPEN, [0, 0o2000000, 0, 0, 0, 0]), RET_ALLOW, "open O_RDONLY (musl)");
        for nr in [0, 1, 9, 202, 228, 318, 332] {
            assert_eq!(v(nr, [0; 6]), RET_ALLOW, "{nr}");
        }
        // Writing a file: any write mode, O_CREAT or O_TRUNC; removal, renaming, links, truncation, attributes.
        for flags in [0o1, 0o2, 0o100, 0o1000, 0o20200002] {
            assert_eq!(v(NR_OPENAT, [-100i64 as u64, 0, flags, 0, 0, 0]), deny, "openat {flags:o}");
            assert_eq!(v(NR_OPEN, [0, flags, 0, 0, 0, 0]), deny, "open {flags:o}");
        }
        for nr in [76, 77, 82, 83, 84, 85, 86, 87, 88, 90, 92, 263, 264, 265, 266, 285, 316, 18, 40, 275, 326] {
            assert_eq!(v(nr, [0; 6]), deny, "{nr}");
        }
        // The network: socket, connect, bind, listen, socketpair, sendto/sendmsg.
        for nr in [41, 42, 49, 50, 53, 44, 46] {
            assert_eq!(v(nr, [2, 1, 0, 0, 0, 0]), deny, "{nr}");
        }
        // Programs and other processes.
        for nr in [57, 58, 59, 322, 101, 310, 311] {
            assert_eq!(v(nr, [0; 6]), RET_KILL_PROCESS, "{nr}");
        }
        assert_eq!(v(NR_CLONE, [0x11, 0, 0, 0, 0, 0]), RET_KILL_PROCESS, "a fork-like clone");
        assert_eq!(v(NR_CLONE, [0x003d_0f00, 0, 0, 0, 0, 0]), RET_ALLOW, "a thread");
        for nr in [62, 200, 234, 425, 426, 427, 437] {
            assert_eq!(v(nr, [0; 6]), deny, "kill, tkill, tgkill, io_uring, openat2: {nr}");
        }
        // Its own limits only; prctl only for thread names.
        assert_eq!(v(NR_PRLIMIT64, [0, 0, 0, 0, 0, 0]), RET_ALLOW, "prlimit64 of itself");
        assert_eq!(v(NR_PRLIMIT64, [1234, 0, 0, 0, 0, 0]), deny, "prlimit64 of another process");
        assert_eq!(v(NR_PRCTL, [15, 0, 0, 0, 0, 0]), RET_ALLOW, "PR_SET_NAME");
        assert_eq!(v(NR_PRCTL, [0x5961_6d61, u64::MAX, 0, 0, 0, 0]), deny, "PR_SET_PTRACER");
        assert_eq!(v(NR_PRCTL, [4, 1, 0, 0, 0, 0]), deny, "PR_SET_DUMPABLE");
    }
}

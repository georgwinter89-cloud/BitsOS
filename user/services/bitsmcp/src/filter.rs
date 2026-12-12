//! The seccomp program bitsmcp runs under once its setup is done (classic BPF, linux-7.3.1/kernel/seccomp.c's
//! rules, SX-1 on V2): x86-64 only (another arch or an x32 number ends the process), the calls a std program
//! needs to serve accepted sockets with threads, `clone` only for threads (CLONE_THREAD), `clone3` ENOSYS (libc
//! falls back), program start and tracing end the process, everything else EPERM: no open, no new socket, no
//! bind, no ioctl, no kill. Together with the gate's root-only descriptors opened before, the service cannot
//! reach the file system or other programs.

pub use seccompbpf::Insn;
use seccompbpf::{RET_ALLOW, RET_ERRNO, RET_KILL_PROCESS, answer, ret};

const EPERM: u32 = 1;

/// Calls the service makes after its setup (x86-64 numbers): memory, threads, time, signals of its own, the
/// accepted sockets and the gate's descriptors.
pub const ALLOWED: &[u32] = &[
    0,   // read
    1,   // write
    3,   // close
    5,   // fstat
    7,   // poll
    8,   // lseek
    9,   // mmap
    10,  // mprotect
    11,  // munmap
    12,  // brk
    13,  // rt_sigaction
    14,  // rt_sigprocmask
    15,  // rt_sigreturn
    19,  // readv
    20,  // writev
    24,  // sched_yield
    25,  // mremap
    28,  // madvise
    35,  // nanosleep
    39,  // getpid
    43,  // accept
    44,  // sendto
    45,  // recvfrom
    48,  // shutdown
    51,  // getsockname
    52,  // getpeername
    54,  // setsockopt
    55,  // getsockopt
    60,  // exit
    72,  // fcntl
    74,  // fsync (MC-8b: the one-time pairing's file, opened before the filter)
    131, // sigaltstack
    157, // prctl (thread names)
    186, // gettid
    202, // futex
    204, // sched_getaffinity
    218, // set_tid_address
    219, // restart_syscall
    228, // clock_gettime
    230, // clock_nanosleep
    231, // exit_group
    234, // tgkill (abort of its own threads)
    262, // newfstatat
    271, // ppoll
    273, // set_robust_list
    288, // accept4
    318, // getrandom
    332, // statx
    334, // rseq
];

/// Calls that end the process: starting a program, tracing, another process's memory, kernel images and modules.
pub const KILLED: &[u32] = &[
    57,  // fork
    58,  // vfork
    59,  // execve
    101, // ptrace
    175, // init_module
    246, // kexec_load
    310, // process_vm_readv
    311, // process_vm_writev
    313, // finit_module
    320, // kexec_file_load
    322, // execveat
];

/// The program, in order.
pub fn program() -> Vec<Insn> {
    let mut p = seccompbpf::start();
    answer(&mut p, KILLED, RET_KILL_PROCESS);
    answer(&mut p, ALLOWED, RET_ALLOW);
    p.push(ret(RET_ERRNO | EPERM));
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use seccompbpf::{AUDIT_ARCH_X86_64, NR_CLONE, NR_CLONE3, verdict};

    #[test]
    fn verdicts() {
        let p = program();
        assert!(p.len() <= 4096, "BPF_MAXINSNS");
        let x86 = AUDIT_ARCH_X86_64;
        // read, write, fsync (the pairing's file), futex, accept4, getrandom (rustls/ring), clock_gettime.
        for nr in [0, 1, 74, 202, 228, 288, 318] {
            assert_eq!(verdict(&p, x86, nr, 0), RET_ALLOW, "{nr}");
        }
        assert_eq!(verdict(&p, x86, 59, 0), RET_KILL_PROCESS, "execve");
        assert_eq!(verdict(&p, x86, 257, 0), RET_ERRNO | 1, "openat is EPERM");
        assert_eq!(verdict(&p, x86, 41, 0), RET_ERRNO | 1, "socket is EPERM");
        assert_eq!(verdict(&p, x86, 49, 0), RET_ERRNO | 1, "bind is EPERM");
        assert_eq!(verdict(&p, x86, 62, 0), RET_ERRNO | 1, "kill is EPERM");
        assert_eq!(verdict(&p, x86, 16, 0), RET_ERRNO | 1, "ioctl is EPERM");
        assert_eq!(verdict(&p, x86, NR_CLONE, 0x003d_0f00), RET_ALLOW, "musl's thread clone");
        assert_eq!(verdict(&p, x86, NR_CLONE, 0x11), RET_KILL_PROCESS, "a fork-like clone");
        assert_eq!(verdict(&p, x86, NR_CLONE3, 0), RET_ERRNO | 38);
        assert_eq!(verdict(&p, 0x4000_0003, 0, 0), RET_KILL_PROCESS, "i386");
        assert_eq!(verdict(&p, x86, 0x4000_0000, 0), RET_KILL_PROCESS, "x32");
        assert!(seccompbpf::jumps_inside(&p), "every jump lands inside the program");
        assert!(ALLOWED.iter().all(|n| !KILLED.contains(n)));
    }
}

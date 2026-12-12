//! The seccomp program bitsinstall runs under after its setup (classic BPF, linux-7.3.1/kernel/seccomp.c; SX-1 on
//! V2). Unlike bitsmcp it keeps the file system and its sockets (the grants file, /proc/<pid>/exe of a
//! confirmer, the confirmer's socket), so the program is a deny list: another arch or an x32 number, starting a
//! program, a fork (clone without CLONE_THREAD), tracing, another process's memory, kernel images and modules,
//! mounts and the raw reboot call end the process; `clone3` is ENOSYS (libc falls back to clone). The kernel
//! acts for it only through the gate, after a decision.

pub use seccompbpf::Insn;
use seccompbpf::{RET_ALLOW, RET_KILL_PROCESS, answer, ret};

/// Calls that end the process (x86-64 numbers).
pub const KILLED: &[u32] = &[
    57,  // fork
    58,  // vfork
    59,  // execve
    101, // ptrace
    155, // pivot_root
    165, // mount
    166, // umount2
    167, // swapon
    168, // swapoff
    169, // reboot (the installer's reboot is the kernel's tool, after a decision)
    172, // iopl
    173, // ioperm
    175, // init_module
    176, // delete_module
    246, // kexec_load
    272, // unshare
    298, // perf_event_open
    308, // setns
    310, // process_vm_readv
    311, // process_vm_writev
    313, // finit_module
    320, // kexec_file_load
    321, // bpf
    322, // execveat
    428, // open_tree
    429, // move_mount
    432, // fsmount
];

pub fn program() -> Vec<Insn> {
    let mut p = seccompbpf::start();
    answer(&mut p, KILLED, RET_KILL_PROCESS);
    p.push(ret(RET_ALLOW));
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use seccompbpf::{AUDIT_ARCH_X86_64, ENOSYS, NR_CLONE, NR_CLONE3, RET_ERRNO, verdict};

    #[test]
    fn verdicts() {
        let p = program();
        assert!(p.len() <= 4096);
        let x86 = AUDIT_ARCH_X86_64;
        // read, write, openat, socket, connect, accept4, getsockopt (SO_PEERCRED), readlinkat, renameat, fsync.
        for nr in [0, 1, 257, 41, 42, 288, 55, 267, 264, 74] {
            assert_eq!(verdict(&p, x86, nr, 0), RET_ALLOW, "{nr}");
        }
        // MC-11, the text console: ioctl, poll, close, getdents64, getrandom, nanosleep, clock_nanosleep.
        for nr in [16, 7, 3, 217, 318, 35, 230] {
            assert_eq!(verdict(&p, x86, nr, 0), RET_ALLOW, "{nr}");
        }
        for nr in [59, 322, 57, 58, 101, 169, 246, 320, 165, 272, 310, 311] {
            assert_eq!(verdict(&p, x86, nr, 0), RET_KILL_PROCESS, "{nr}");
        }
        assert_eq!(verdict(&p, x86, NR_CLONE, 0x003d_0f00), RET_ALLOW, "a thread");
        assert_eq!(verdict(&p, x86, NR_CLONE, 0x11), RET_KILL_PROCESS, "a fork-like clone");
        assert_eq!(verdict(&p, x86, NR_CLONE3, 0), RET_ERRNO | ENOSYS);
        assert_eq!(verdict(&p, 0x4000_0003, 0, 0), RET_KILL_PROCESS, "i386");
        assert_eq!(verdict(&p, x86, 0x4000_0001, 0), RET_KILL_PROCESS, "x32");
        assert!(seccompbpf::jumps_inside(&p), "every jump lands inside the program");
    }
}

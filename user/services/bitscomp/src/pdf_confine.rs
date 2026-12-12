//! The PDF converter's walls (`bitscomp pdf-pages`, pdf_pages.rs), set before PDFium is loaded: PDFium is C++ and
//! the PDF comes from a program, so a PDF that takes PDFium over must find a process that can do nothing with
//! Georg's rights. The pattern is ctxd's extract worker's (its `extract/pool.rs` and `extract/filter.rs`): limits
//! first, then a seccomp program (classic BPF, linux-7.3.1/kernel/seccomp.c's rules; the shared parts are
//! `seccompbpf`'s, each service keeps its own list, as that crate says).
//!
//! The limits: its address space at what it has mapped now plus half of what the machine has free
//! (`files_thumbs::memory_now`, the bound the file view's decodes take), so a PDF whose pictures unpack to more
//! ends this process and never sends the OOM killer after another; 16 open files (stdin, stdout, stderr, the
//! library while it loads, a font folder and a font file: a parser needs no more); no file written (FSIZE 0). Soft
//! and hard alike, so it cannot raise them. No CPU limit: a long PDF may take long (Georg: no page limit), and the
//! program that asked ends it by ending its line (pwin/pages.rs kills the converter).
//!
//! The filter: no network (every socket call EPERM), no program started (execve, fork: the process ends), no file
//! written or changed (open/openat only read-only, the rest EPERM). The list is ctxd's worker's but for these
//! differences: no watch thread (no prctl), no CPU budget (no prlimit64 or setrlimit), and getdents64, with which
//! PDFium lists the system's font folders for a font a PDF names but does not carry.

use seccompbpf::{Insn, RET_ALLOW, RET_ERRNO, RET_KILL_PROCESS, answer, answer_by_flags, ret};

const EPERM: u32 = 1;
const NR_OPEN: u32 = 2;
const NR_OPENAT: u32 = 257;
/// O_WRONLY | O_RDWR | O_CREAT | O_TRUNC (O_TMPFILE needs a write mode too).
const WRITE_FLAGS: u32 = 0o1 | 0o2 | 0o100 | 0o1000;
/// Open files after the walls (see the module's words).
const FILES: u64 = 16;

/// Calls the converter makes inside its walls (x86-64 numbers): loading PDFium, its memory, reading the PDF and the
/// fonts, writing the pages to stdout.
pub const ALLOWED: &[u32] = &[
    0,   // read
    1,   // write (stdout, stderr; RLIMIT_FSIZE 0 for files)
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
    131, // sigaltstack
    186, // gettid
    202, // futex
    204, // sched_getaffinity
    217, // getdents64 (PDFium's font folders)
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
    p.push(ret(RET_ERRNO | EPERM));
    p
}

/// The address space this process may have: what it has mapped now (`VmSize` of its `status`) and `free`.
pub fn address_space(status: &str, free: u64) -> Result<u64, String> {
    let kb = status.lines().find_map(|l| l.strip_prefix("VmSize:")).and_then(|v| v.trim().strip_suffix("kB")).and_then(|v| v.trim().parse::<u64>().ok());
    Ok(kb.ok_or("/proc/self/status nennt kein VmSize")? * 1024 + free)
}

/// Puts this process inside its walls: the limits, then the filter (for this thread and any it starts later; the
/// converter starts none). Err: why not, in Georg's words.
pub fn confine() -> Result<(), String> {
    let walls = |why: String| format!("BitsOS kann PDFs gerade nicht abgeschirmt umwandeln ({why}).");
    let status = std::fs::read_to_string("/proc/self/status").map_err(|e| walls(format!("/proc/self/status: {e}")))?;
    let space = address_space(&status, crate::files_thumbs::memory_now(1).map_err(walls)?).map_err(walls)?;
    for (res, name, v) in [(libc::RLIMIT_AS, "AS", space), (libc::RLIMIT_NOFILE, "NOFILE", FILES), (libc::RLIMIT_FSIZE, "FSIZE", 0)] {
        usys::prlimit64(0, res as usize, Some((v, v))).map_err(|e| walls(format!("{name}: {e}")))?;
    }
    let prog: Vec<(u16, u8, u8, u32)> = program().iter().map(|i| (i.code, i.jt, i.jf, i.k)).collect();
    usys::seccomp::set_filter(&prog).map(drop).map_err(|e| walls(format!("seccomp: {e}")))
}

#[cfg(test)]
#[path = "pdf_confine_tests.rs"]
mod tests;

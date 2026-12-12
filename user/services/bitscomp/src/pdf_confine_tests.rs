use super::*;
use seccompbpf::{AUDIT_ARCH_X86_64, NR_CLONE, verdict_args};

fn v(nr: u32, args: [u64; 6]) -> u32 {
    verdict_args(&program(), AUDIT_ARCH_X86_64, nr, args)
}

/// The PDF converter's filter lets PDFium load, read the PDF and its fonts and write the pages to stdout, and
/// refuses what a PDF that took PDFium over would want: the network, writing or changing files, starting a program,
/// another process, raising its own limits. Without the filter none of these is refused.
#[test]
fn the_converter_reads_and_writes_its_pages_and_does_nothing_else() {
    let p = program();
    assert!(p.len() <= 4096, "BPF_MAXINSNS");
    assert!(seccompbpf::jumps_inside(&p), "every jump lands inside the program");
    assert!(ALLOWED.iter().all(|n| !KILLED.contains(n)));
    let deny = RET_ERRNO | EPERM;
    // Loading a library and reading files and folders: open and openat read-only, read, mmap, getdents64.
    assert_eq!(v(NR_OPENAT, [-100i64 as u64, 0, 0o2000000, 0, 0, 0]), RET_ALLOW, "openat O_RDONLY|O_CLOEXEC");
    assert_eq!(v(NR_OPENAT, [-100i64 as u64, 0, 0o2200000, 0, 0, 0]), RET_ALLOW, "openat O_DIRECTORY (a font folder)");
    assert_eq!(v(NR_OPEN, [0, 0, 0, 0, 0, 0]), RET_ALLOW, "open O_RDONLY");
    for nr in [0, 1, 3, 9, 10, 11, 12, 17, 202, 217, 228, 231, 262, 318, 332] {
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
    // The network: socket, connect, bind, listen, socketpair, sendto, sendmsg.
    for nr in [41, 42, 49, 50, 53, 44, 46] {
        assert_eq!(v(nr, [2, 1, 0, 0, 0, 0]), deny, "{nr}");
    }
    // Programs and other processes end it; a thread is no program.
    for nr in [57, 58, 59, 322, 101, 310, 311] {
        assert_eq!(v(nr, [0; 6]), RET_KILL_PROCESS, "{nr}");
    }
    assert_eq!(v(NR_CLONE, [0x11, 0, 0, 0, 0, 0]), RET_KILL_PROCESS, "a fork-like clone");
    assert_eq!(v(NR_CLONE, [0x003d_0f00, 0, 0, 0, 0, 0]), RET_ALLOW, "a thread");
    // Signals to others, io_uring, openat2 (whose flags the filter cannot see), its own limits, prctl.
    for nr in [62, 200, 234, 425, 426, 427, 437, 160, 302, 157] {
        assert_eq!(v(nr, [0; 6]), deny, "{nr}");
    }
}

/// The address space bound is what the converter has mapped when it is set plus the free memory it is given; a
/// status without VmSize sets no bound (the converter says so and draws nothing).
#[test]
fn the_address_space_is_what_is_mapped_and_the_free_share() {
    let status = "Name:\tbitscomp\nVmPeak:\t  300000 kB\nVmSize:\t  204800 kB\nVmRSS:\t 1000 kB\n";
    assert_eq!(address_space(status, 1 << 30), Ok((204800 << 10) + (1 << 30)));
    assert!(address_space("Name:\tbitscomp\n", 1 << 30).is_err_and(|e| e.contains("VmSize")));
}

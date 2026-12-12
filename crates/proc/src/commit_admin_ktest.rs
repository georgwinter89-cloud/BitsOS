//! ktest `mm.commit.admin_reserve` (QemuOnly: overcommit mode 2 holds the whole machine meanwhile): mode 2's admin
//! reserve as Linux's `__vm_enough_memory` keeps it back (mm/util.c, `cap_vm_enough_memory`): a program of uid 1000
//! without CAP_SYS_ADMIN is refused where the kernel (every capability) still gets the same mapping. It runs the
//! real path a program takes: its own mmap syscall, the capability read from its credentials through the hook
//! `proc::init` installs (`mm::limits::set_admin_check`).

use crate::ktests::{ended, image, start_as};
use crate::ExitStatus;
use alloc::vec::Vec;
use ktest::{kassert, ktest, TestResult};
use mm::linux::{MAP_ANONYMOUS, MAP_PRIVATE};
use mm::overcommit_ktest::Sysctl;

const P: u64 = 4096;
const N: u64 = 16;

/// `mmap(0, len, PROT_READ|PROT_WRITE, MAP_PRIVATE|MAP_ANONYMOUS, -1, 0)`, then `exit_group(1)` if it failed and
/// `exit_group(0)` if not: `mov eax, 9; xor edi, edi; mov rsi, len; mov edx, 3; mov r10d, 0x22; mov r8, -1;
/// xor r9d, r9d; syscall; shr rax, 63; mov edi, eax; mov eax, 231; syscall`.
fn mapper(len: u64) -> Vec<u8> {
    let mut c = Vec::new();
    c.extend_from_slice(&[0xb8, 9, 0, 0, 0, 0x31, 0xff, 0x48, 0xbe]);
    c.extend_from_slice(&len.to_le_bytes());
    c.extend_from_slice(&[0xba, 3, 0, 0, 0, 0x41, 0xba, 0x22, 0, 0, 0, 0x49, 0xc7, 0xc0, 0xff, 0xff, 0xff, 0xff, 0x45, 0x31, 0xc9, 0x0f, 0x05]);
    c.extend_from_slice(&[0x48, 0xc1, 0xe8, 0x3f, 0x89, 0xc7, 0xb8, 0xe7, 0, 0, 0, 0x0f, 0x05]);
    c
}

fn admin_reserve() -> TestResult {
    let (w, _) = start_as("/ab-ktest/commit-admin", &image(&mapper(N * P), false), &["mapper"], None, true, 1000, 0)?;
    kassert!(!w.capable(crate::cred::Cap::SysAdmin), "the uid 1000 program holds CAP_SYS_ADMIN");
    let admin = mm::overcommit::admin_reserve_kbytes() / 4;
    kassert!(admin >= 8 * N, "an admin reserve of {admin} pages leaves the test no room");
    let st = {
        // Room for N pages and half the admin reserve: enough for the kernel, not for a program without it.
        let _s = Sysctl::never(mm::commit::committed() + N + admin / 2)?;
        let k = w.mm.sys_mmap(0, N * P, 3, MAP_ANONYMOUS | MAP_PRIVATE, 0);
        kassert!(k.is_ok(), "the kernel's own mmap of {N} pages was refused: {k:?}");
        w.release();
        ended(&w, 30)?
    };
    kassert!(st == ExitStatus::Exited(1), "the uid 1000 program's mmap of {N} pages: {} (want exit 1, ENOMEM)", st.describe());
    Ok(())
}
// proves: in overcommit mode 2 a uid-1000 program is refused the admin reserve that the kernel may use
ktest!("mm.commit.admin_reserve", QemuOnly, admin_reserve);

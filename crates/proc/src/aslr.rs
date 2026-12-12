//! Address space layout randomization for programs as Linux 7.3.1 does it on x86-64 (pure; the draws come
//! through `Draw`, so the host tests feed fixed ones).
//!
//! Per exec (fs/binfmt_elf.c:1020): `PF_RANDOMIZE` = no ADDR_NO_RANDOMIZE in the personality and a non-zero
//! `kernel.randomize_va_space` (read once). Then, in Linux's order: the mmap base (`arch_pick_mmap_layout`,
//! arch/x86/mm/mmap.c:62-131), the stack top (`randomize_stack_top`, mm/util.c:341, then `arch_align_stack` and
//! PAGE_ALIGN in `setup_arg_pages`, fs/exec.c:640), a dynamic PIE's base (`ELF_ET_DYN_BASE + arch_mmap_rnd()`,
//! binfmt_elf.c:1139), the break (`arch_randomize_brk`, binfmt_elf.c:1316-1347, only with randomize_va_space 2
//! and above) and the second `arch_align_stack` under the strings (`create_elf_tables`, binfmt_elf.c:192). The
//! interpreter and the vDSO need nothing of their own: both are placed by mmap below the (random) mmap base.
//!
//! 32-bit programs: V2 starts none (an i386 ELF is ENOEXEC), so `vm.mmap_rnd_compat_bits` is only the knob.

use crate::elf::PAGE;
use crate::load::ELF_ET_DYN_BASE;
use core::ops::RangeInclusive;
use core::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use uapi::ab::personality::{ADDR_NO_RANDOMIZE, PER_CLEAR_ON_SETID};

/// `kernel.randomize_va_space` (mm/memory.c:121, default 2 without CONFIG_COMPAT_BRK as on CachyOS).
static VA_SPACE: AtomicI32 = AtomicI32::new(2);
/// `vm.mmap_rnd_bits` (CONFIG_ARCH_MMAP_RND_BITS 28) and `vm.mmap_rnd_compat_bits` (8).
static RND_BITS: AtomicU32 = AtomicU32::new(28);
static COMPAT_BITS: AtomicU32 = AtomicU32::new(8);
/// Their ranges on x86-64 (arch/x86/Kconfig:362-368, mm/mmap.c:1516-1537).
pub const RND_BITS_RANGE: RangeInclusive<u32> = 28..=32;
pub const COMPAT_BITS_RANGE: RangeInclusive<u32> = 8..=16;

/// `DEFAULT_MAP_WINDOW`: the task size a 64-bit program's layout is computed for.
const TASK_SIZE: u64 = hal::USER_TOP;
/// x86-64's `STACK_RND_MASK` for 64-bit programs (asm/elf.h:326): up to 16 GiB of stack randomization.
const STACK_RND_MASK: u64 = 0x3f_ffff;
/// `stack_guard_gap` (256 pages).
const STACK_GUARD_GAP: u64 = 256 * PAGE;
const SIZE_128M: u64 = 128 << 20;
/// `arch_randomize_brk`'s range for a 64-bit program.
const BRK_RANGE: u64 = 1 << 30;

pub fn va_space() -> i32 {
    VA_SPACE.load(Ordering::Relaxed)
}

/// `proc_dointvec`: every int is taken; above 2 acts as 2, a negative one randomizes but keeps the break.
pub fn set_va_space(v: i32) {
    VA_SPACE.store(v, Ordering::Relaxed);
}

pub fn rnd_bits() -> u32 {
    RND_BITS.load(Ordering::Relaxed)
}

pub fn compat_bits() -> u32 {
    COMPAT_BITS.load(Ordering::Relaxed)
}

/// `proc_dointvec_minmax`: false (EINVAL) outside `RND_BITS_RANGE`, nothing changed.
pub fn set_rnd_bits(v: i64) -> bool {
    set_in(&RND_BITS, v, RND_BITS_RANGE)
}

pub fn set_compat_bits(v: i64) -> bool {
    set_in(&COMPAT_BITS, v, COMPAT_BITS_RANGE)
}

fn set_in(at: &AtomicU32, v: i64, range: RangeInclusive<u32>) -> bool {
    match u32::try_from(v) {
        Ok(v) if range.contains(&v) => {
            at.store(v, Ordering::Relaxed);
            true
        }
        _ => false,
    }
}

/// Where the random numbers come from: Linux's `get_random_long` and `get_random_u16`.
pub trait Draw {
    fn long(&mut self) -> u64;
    fn u16(&mut self) -> u16;
}

/// The kernel's random pool (FS-2's ChaCha20 generator, seeded from RDSEED/RDRAND), one fill per exec.
pub(crate) struct Pool {
    buf: [u8; 64],
    used: usize,
}

impl Pool {
    pub(crate) fn new() -> Pool {
        Pool { buf: [0; 64], used: 64 }
    }

    fn take<const N: usize>(&mut self) -> [u8; N] {
        if self.used + N > self.buf.len() {
            crate::random_bytes(&mut self.buf);
            self.used = 0;
        }
        let mut out = [0u8; N];
        out.copy_from_slice(&self.buf[self.used..self.used + N]);
        self.used += N;
        out
    }
}

impl Draw for Pool {
    fn long(&mut self) -> u64 {
        u64::from_le_bytes(self.take())
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take())
    }
}

/// `PF_RANDOMIZE` for an exec with `personality` and the sysctl's value `va_space`.
pub fn randomizes(personality: u32, va_space: i32) -> bool {
    personality & ADDR_NO_RANDOMIZE == 0 && va_space != 0
}

/// The personality the layout is decided with: `begin_new_exec` clears PER_CLEAR_ON_SETID for a set-id exec
/// (fs/exec.c:1241) before binfmt_elf looks at ADDR_NO_RANDOMIZE.
pub fn exec_personality(personality: u32, setid: bool) -> u32 {
    if setid { personality & !PER_CLEAR_ON_SETID } else { personality }
}

/// What one exec decided: randomize or not, the sysctl's value it read, the raw soft RLIMIT_STACK
/// (`bprm->rlim_stack`, fs/exec.c:273: not V2's clamped stack size) and the mmap bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exec {
    pub randomize: bool,
    pub va_space: i32,
    pub rlim_stack: u64,
    pub bits: u32,
}

impl Exec {
    /// The decision for an exec with `personality` (already cleared for set-id) and a soft RLIMIT_STACK.
    pub fn new(personality: u32, rlim_stack: u64) -> Exec {
        let va = va_space();
        Exec { randomize: randomizes(personality, va), va_space: va, rlim_stack, bits: rnd_bits() }
    }
}

/// The random places one exec gets, before anything is mapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Where top-down mmap starts (`mm->mmap_base`).
    pub mmap_top: u64,
    /// The end of the stack mapping; the strings start 8 bytes below it.
    pub stack_end: u64,
    /// A dynamic PIE's base before its alignment.
    pub dyn_base: u64,
}

/// The layout of `ex`, drawn in Linux's order.
pub fn layout(ex: &Exec, r: &mut dyn Draw) -> Layout {
    let mmap_top = mmap_base(arch_rnd(ex, r), ex.rlim_stack, ex.randomize);
    let stack_end = page_align(align_stack(stack_top(ex.randomize, r), ex.randomize, r));
    let dyn_base = ELF_ET_DYN_BASE + arch_rnd(ex, r);
    Layout { mmap_top, stack_end, dyn_base }
}

/// `arch_rnd(mmap_rnd_bits)`: pages up to 2^bits (1 TiB with 28 bits).
fn arch_rnd(ex: &Exec, r: &mut dyn Draw) -> u64 {
    if !ex.randomize {
        return 0;
    }
    (r.long() & ((1u64 << ex.bits) - 1)) << 12
}

/// Linux's `mmap_base(rnd, task_size, rlim_stack)`: room for the stack limit, its randomization and the guard
/// gap below the stack, at least 128 MiB and at most 5/6 of the task size, then the random part.
pub fn mmap_base(rnd: u64, rlim_cur: u64, randomize: bool) -> u64 {
    let mut gap = rlim_cur;
    let pad = (if randomize { STACK_RND_MASK << 12 } else { 0 }) + STACK_GUARD_GAP;
    // Values close to RLIM_INFINITY would overflow: the gap stays as it is and the clamp takes over.
    if let Some(g) = gap.checked_add(pad) {
        gap = g;
    }
    let gap = gap.clamp(SIZE_128M, TASK_SIZE / 6 * 5);
    page_align(TASK_SIZE - gap - rnd)
}

/// `randomize_stack_top(STACK_TOP)`.
fn stack_top(randomize: bool, r: &mut dyn Draw) -> u64 {
    let rnd = if randomize { (r.long() & STACK_RND_MASK) << 12 } else { 0 };
    page_align(TASK_SIZE) - rnd
}

/// `arch_align_stack(sp)`: up to 8191 bytes lower (`get_random_u32_below(8192)`, which for a power of two
/// below 2^16 is the top 13 bits of a u16), always 16-byte aligned. Linux reads the personality and the sysctl
/// again here; V2 uses the exec's one decision (they differ only if root writes the sysctl during this exec).
pub fn align_stack(sp: u64, randomize: bool, r: &mut dyn Draw) -> u64 {
    let sp = if randomize { sp - ((u64::from(r.u16()) * 8192) >> 16) } else { sp };
    sp & !15
}

/// Where the break starts for an image whose plain break is `brk` (`moved`: a static-PIE's, which Linux has
/// already moved to ELF_ET_DYN_BASE).
pub fn brk_start(ex: &Exec, brk: u64, moved: bool, r: &mut dyn Draw) -> u64 {
    if !ex.randomize || ex.va_space <= 1 {
        return brk;
    }
    // Without the move a page of gap stays after the bss.
    let brk = if moved { brk } else { brk + PAGE };
    randomize_page(brk, BRK_RANGE, r)
}

/// `randomize_page(start, range)` (mm/util.c:371): a page in `[start, start + range)`, `start` aligned up first.
/// The modulo is Linux's own.
pub fn randomize_page(start: u64, range: u64, r: &mut dyn Draw) -> u64 {
    let (mut start, mut range) = (start, range);
    if !start.is_multiple_of(PAGE) {
        range = range.wrapping_sub(page_align(start) - start);
        start = page_align(start);
    }
    if start > u64::MAX - range {
        range = u64::MAX - start;
    }
    range >>= 12;
    if range == 0 {
        return start;
    }
    start + ((r.long() % range) << 12)
}

fn page_align(a: u64) -> u64 {
    a.next_multiple_of(PAGE)
}

#[cfg(test)]
#[path = "aslr_tests.rs"]
mod tests;

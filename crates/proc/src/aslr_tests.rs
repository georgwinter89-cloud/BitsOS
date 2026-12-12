extern crate std;
use super::*;

const TOP: u64 = 0x7fff_ffff_f000;
const MIB: u64 = 1 << 20;

/// Every draw gives the same values.
struct Fixed(u64, u16);
impl Draw for Fixed {
    fn long(&mut self) -> u64 {
        self.0
    }
    fn u16(&mut self) -> u16 {
        self.1
    }
}

/// Each draw a new value (a fixed odd step through the whole range).
struct Counting(u64);
impl Draw for Counting {
    fn long(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0
    }
    fn u16(&mut self) -> u16 {
        (self.long() >> 48) as u16
    }
}

fn ex(randomize: bool, va_space: i32) -> Exec {
    Exec { randomize, va_space, rlim_stack: 8 * MIB, bits: 28 }
}

#[test]
fn the_decision_as_binfmt_elf_makes_it() {
    assert!(randomizes(0, 2) && randomizes(0, 1) && randomizes(0, -1) && randomizes(0, 7));
    assert!(!randomizes(0, 0));
    assert!(!randomizes(ADDR_NO_RANDOMIZE, 2));
    assert!(randomizes(0x0200000, 2), "ADDR_COMPAT_LAYOUT alone does not stop it");
    // A set-id exec drops ADDR_NO_RANDOMIZE (and the other PER_CLEAR_ON_SETID bits) first.
    assert_eq!(exec_personality(ADDR_NO_RANDOMIZE | 0x0008, true), 0x0008);
    // Linux's PER_CLEAR_ON_SETID as a number (uapi/linux/personality.h:31), so the constant is checked too.
    assert_eq!(exec_personality(0x0074_0000 | 0x0008, true), 0x0008);
    assert_eq!(exec_personality(ADDR_NO_RANDOMIZE, false), ADDR_NO_RANDOMIZE);
    assert!(randomizes(exec_personality(ADDR_NO_RANDOMIZE, true), 2));
}

#[test]
fn mmap_base_as_linux() {
    // `setarch -R` with an 8 MiB stack: the host shows ld.so ending at 0x7ffff7fff000.
    assert_eq!(mmap_base(0, 8 * MIB, false), 0x7fff_f7ff_f000);
    // With randomization the gap holds the 16 GiB of stack randomization and the guard gap.
    assert_eq!(mmap_base(0, 8 * MIB, true), TOP - 8 * MIB - (0x3f_ffff << 12) - MIB);
    assert_eq!(mmap_base(0, 8 * MIB, true), 0x7ffb_ff70_0000);
    assert_eq!(mmap_base(0x1000, 8 * MIB, true), 0x7ffb_ff6f_f000);
    // The 128 MiB floor, the 5/6 ceiling, RLIM_INFINITY (no overflow: the ceiling takes it).
    assert_eq!(mmap_base(0, 0, false), TOP - 128 * MIB);
    assert_eq!(mmap_base(0, 1 << 46, true), TOP - (1 << 46) - (0x3f_ffff << 12) - MIB, "below the ceiling");
    assert_eq!(mmap_base(0, 0x7000_0000_0000, true), 0x1555_5555_6000);
    assert_eq!(mmap_base(0, u64::MAX, false), 0x1555_5555_6000);
    assert_eq!(mmap_base(0, u64::MAX - 0x1000, true), 0x1555_5555_6000);
}

#[test]
fn mmap_random_part_follows_the_bits() {
    let mut all = Fixed(u64::MAX, u16::MAX);
    let e28 = ex(true, 2);
    let l = layout(&e28, &mut all);
    assert_eq!(l.mmap_top, mmap_base(((1 << 28) - 1) << 12, 8 * MIB, true));
    assert_eq!(l.dyn_base, ELF_ET_DYN_BASE + (((1 << 28) - 1) << 12), "a fresh draw of the same bits");
    let e32 = Exec { bits: 32, ..e28 };
    assert_eq!(layout(&e32, &mut all).mmap_top, mmap_base(((1 << 32) - 1) << 12, 8 * MIB, true));
    // The lowest base with 28 bits stays above 0x7000_0000_0000 (Wine's seccomp filter takes native code there).
    assert!(l.mmap_top > 0x7EFB_0000_0000);
}

#[test]
fn stack_top_and_its_alignment() {
    // Off: the stack ends at the top of user space, the strings' pointer only 16-aligned.
    let mut z = Fixed(0, 0);
    assert_eq!(layout(&ex(false, 0), &mut z).stack_end, TOP);
    assert_eq!(align_stack(TOP - 9, false, &mut z), TOP - 16);
    // The largest draws: 16 GiB - 4 KiB lower, then 8191 bytes, 16-aligned (two pages), page-aligned up again.
    let mut all = Fixed(u64::MAX, u16::MAX);
    let l = layout(&ex(true, 2), &mut all);
    assert_eq!(l.stack_end, TOP - (0x3f_ffff << 12) - 8192);
    assert_eq!(layout(&ex(true, 2), &mut Fixed(0, 4096 * 8)).stack_end, TOP - 4096, "4096 bytes: one page");
    assert_eq!(align_stack(TOP, true, &mut all), (TOP - 8191) & !15);
    assert_eq!(align_stack(TOP, true, &mut Fixed(0, 7)), TOP, "a u16 below 8 is no shift");
    assert_eq!(align_stack(TOP, true, &mut Fixed(0, 8)), TOP - 16, "1 byte lower, then 16-aligned");
}

#[test]
fn randomize_page_as_mm_util() {
    assert_eq!(randomize_page(0x5000, 0x10_000, &mut Fixed(3, 0)), 0x8000);
    assert_eq!(randomize_page(0x5000, 0x10_000, &mut Fixed(16 + 3, 0)), 0x8000, "the modulo");
    // An unaligned start goes up, the range shrinks by the difference: 0x5800..0x9800 has 3 whole pages.
    assert_eq!(randomize_page(0x5800, 0x4000, &mut Fixed(2, 0)), 0x6000 + 0x2000);
    assert_eq!(randomize_page(0x5800, 0x4000, &mut Fixed(3, 0)), 0x6000);
    // No whole page: the start itself.
    assert_eq!(randomize_page(0x5000, 0xfff, &mut Fixed(9, 0)), 0x5000);
    // The range is capped at the end of the address space.
    assert_eq!(randomize_page(u64::MAX - 0x2fff, 1 << 30, &mut Fixed(5, 0)), u64::MAX - 0x2fff + 0x1000);
}

#[test]
fn brk_for_every_mode() {
    const END: u64 = 0x5555_5555_a000;
    let pie_brk = crate::load::PIE_BRK;
    let mut d = Fixed(5, 0);
    for va in [0, 1] {
        assert_eq!(brk_start(&ex(va != 0, va), END, false, &mut d), END, "va_space {va}: the break follows the image");
        assert_eq!(brk_start(&ex(va != 0, va), pie_brk, true, &mut d), pie_brk, "va_space {va}: a static-PIE's at ELF_ET_DYN_BASE");
    }
    assert_eq!(brk_start(&ex(true, -1), END, false, &mut d), END, "a negative value keeps the break");
    assert_eq!(brk_start(&ex(false, 2), END, false, &mut d), END, "ADDR_NO_RANDOMIZE");
    // 2 (and above): one page of gap, then a page inside 1 GiB.
    for va in [2, 3] {
        assert_eq!(brk_start(&ex(true, va), END, false, &mut d), END + 0x1000 + 5 * 0x1000);
        assert_eq!(brk_start(&ex(true, va), pie_brk, true, &mut d), pie_brk + 5 * 0x1000, "no gap page after the move");
    }
    let top = brk_start(&ex(true, 2), END, false, &mut Fixed(u64::MAX, 0));
    assert_eq!(top, END + 0x1000 + ((u64::MAX % (1 << 18)) << 12));
    assert!(top < END + 0x1000 + (1 << 30));
}

#[test]
fn many_draws_stay_in_linux_ranges() {
    let mut r = Counting(1);
    let e = ex(true, 2);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..512 {
        let l = layout(&e, &mut r);
        for a in [l.mmap_top, l.stack_end] {
            assert!(a.is_multiple_of(PAGE), "{a:#x}");
        }
        assert!(l.stack_end <= TOP && l.stack_end >= TOP - (0x3f_ffff << 12) - 8192, "{:#x}", l.stack_end);
        assert!(l.mmap_top <= mmap_base(0, 8 * MIB, true) && l.mmap_top >= mmap_base(((1 << 28) - 1) << 12, 8 * MIB, true));
        assert!(l.dyn_base >= ELF_ET_DYN_BASE && l.dyn_base < ELF_ET_DYN_BASE + (1 << 40));
        // The mmap area never reaches the lowest stack this exec could get.
        assert!(l.mmap_top < l.stack_end - 8 * MIB);
        let b = brk_start(&e, 0x5555_5555_a000, false, &mut r);
        assert!(b.is_multiple_of(PAGE) && b > 0x5555_5555_a000 && b < 0x5555_5555_b000 + (1 << 30));
        let sp = align_stack(l.stack_end - 100, true, &mut r);
        assert!(sp.is_multiple_of(16) && sp > l.stack_end - 100 - 8192);
        seen.insert((l.mmap_top, l.stack_end, l.dyn_base, b));
    }
    assert_eq!(seen.len(), 512, "no two layouts alike");
}

#[test]
fn knobs_keep_linux_ranges() {
    assert!(!set_rnd_bits(27) && !set_rnd_bits(33) && !set_rnd_bits(-28));
    assert_eq!(rnd_bits(), 28);
    assert!(set_rnd_bits(32) && rnd_bits() == 32);
    assert!(set_rnd_bits(28) && rnd_bits() == 28);
    assert!(!set_compat_bits(7) && !set_compat_bits(17));
    assert!(set_compat_bits(16) && compat_bits() == 16);
    assert!(set_compat_bits(8) && compat_bits() == 8);
}

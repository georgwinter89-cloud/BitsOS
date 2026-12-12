//! W53 AS ktests: address space layout randomization as programs get it, read from their own address space
//! before the first instruction (held): starts of the same static-PIE (hal's `stack_report`) and of the same
//! dynamic PIE (glibc's `dyn-hello` with its ld.so) land at different places inside Linux's ranges; under
//! ADDR_NO_RANDOMIZE at Linux's fixed ones; `kernel.randomize_va_space` 0, 1, 2 and -1 and `vm.mmap_rnd_bits` 32
//! act as on Linux. The exec path (fork, personality, execve) is `ab.aslr.program` (syscall crate, `abi-aslr`
//! against CachyOS).

use crate::ktests::{PROG, ended, image, need};
use crate::ktests_ab8::{aux, link_libs};
use crate::stdio::Capture;
use crate::elf::PAGE;
use crate::{ExitStatus, SpawnOptions, aslr, elf, load};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use ktest::{TestResult, kassert, ktest};
use mm::VmaKind;
use uapi::ab::personality::ADDR_NO_RANDOMIZE;
use uapi::auxv::*;
use vfs::File;

const TOP: u64 = hal::USER_TOP;
/// Starts compared per case: with 2^18 or more places per draw, two equal by chance about once in 40000 runs.
const RUNS: usize = 4;

/// Where one start put things.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen {
    stack_end: u64,
    /// The highest end below the stack: the static-PIE's image or the loader, both right below the mmap base.
    mmap_top: u64,
    vdso: u64,
    /// The program's load bias (AT_ENTRY less the file's entry).
    bias: u64,
    interp_base: u64,
    brk: u64,
    /// The rsp `stack_report` saw (0 for the dynamic program).
    rsp: u64,
    random: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prog {
    StaticPie,
    DynamicPie,
}

/// Starts `prog` held with `personality`, reads its layout, lets it run to its end.
fn observe(prog: Prog, personality: u32) -> Result<(Seen, elf::Elf), String> {
    let out = Capture::new(1 << 16);
    let mut o = SpawnOptions::new(&["aslr"], &[], PROG);
    o.stdout = Some(out.clone() as Arc<dyn File>);
    o.held = true;
    o.personality = personality;
    let (p, e) = match prog {
        Prog::StaticPie => {
            let img = image(need(hal::entry::test_programs::stack_report())?, true);
            let e = elf::Elf::parse(&img, TOP)?;
            (crate::spawn_image_with("/ab-ktest/aslr", &img, &o).map_err(|e| format!("spawn: {e}"))?, e)
        }
        Prog::DynamicPie => {
            let img = crate::read_program(&vfs::root_ns(), "/bin/dyn-hello").map_err(|e| format!("{e}"))?;
            let e = elf::Elf::parse(&img, TOP)?;
            (crate::spawn_with("/bin/dyn-hello", &o).map_err(|e| format!("spawn: {e}"))?, e)
        }
    };
    let auxv = p.saved_auxv.lock().clone();
    let at = |key| aux(&auxv, key).ok_or(format!("no auxv entry {key}"));
    let vmas = p.mm.vmas();
    let stack_end = vmas.iter().find(|v| v.kind == VmaKind::Stack).map(|v| v.end).ok_or("no stack mapping")?;
    let mmap_top = vmas.iter().filter(|v| v.kind != VmaKind::Stack).map(|v| v.end).max().unwrap_or(0);
    let mut random = alloc::vec![0u8; 16];
    p.mm.copy_from_user(&mut random, at(AT_RANDOM)?).map_err(|e| format!("AT_RANDOM: {e:?}"))?;
    let brk = p.mm.current_brk();
    p.release();
    let st = ended(&p, 60)?;
    kassert!(st == ExitStatus::Exited(0), "{}: {:?}", st.describe(), String::from_utf8_lossy(&out.contents()));
    let rsp = match prog {
        Prog::StaticPie => u64::from_le_bytes(out.contents().get(..8).ok_or("no rsp reported")?.try_into().map_err(|_| "rsp")?),
        Prog::DynamicPie => 0,
    };
    let bias = at(AT_ENTRY)?.wrapping_sub(e.entry);
    Ok((Seen { stack_end, mmap_top, vdso: at(AT_SYSINFO_EHDR)?, bias, interp_base: at(AT_BASE)?, brk, rsp, random }, e))
}

fn runs(prog: Prog, personality: u32) -> Result<(Vec<Seen>, elf::Elf), String> {
    let mut v = Vec::new();
    let mut e = None;
    for _ in 0..RUNS {
        let (s, el) = observe(prog, personality)?;
        v.push(s);
        e = Some(el);
    }
    Ok((v, e.ok_or("no run")?))
}

fn all_differ(v: &[Seen], f: impl Fn(&Seen) -> u64) -> bool {
    (0..v.len()).all(|i| (i + 1..v.len()).all(|j| f(&v[i]) != f(&v[j])))
}

/// The image end of a run (the break's start without randomization).
fn image_end(prog: Prog, e: &elf::Elf, s: &Seen) -> u64 {
    match prog {
        Prog::StaticPie => load::PIE_BRK,
        Prog::DynamicPie => s.bias + e.span().1,
    }
}

/// Every run lies inside Linux's ranges for a random layout; `brk_random`: randomize_va_space 2.
fn in_linux_ranges(prog: Prog, e: &elf::Elf, v: &[Seen], brk_random: bool) -> TestResult {
    let (lo, hi) = (aslr::mmap_base(((1 << 28) - 1) << 12, crate::STACK_SIZE, true), aslr::mmap_base(0, crate::STACK_SIZE, true));
    for s in v {
        kassert!(s.stack_end % PAGE == 0 && s.stack_end <= TOP && s.stack_end >= TOP - (0x3f_ffff << 12) - 2 * PAGE, "stack end {:#x}", s.stack_end);
        kassert!(s.mmap_top % PAGE == 0 && (lo..=hi).contains(&s.mmap_top), "mmap base {:#x} outside {lo:#x}..={hi:#x}", s.mmap_top);
        kassert!(s.vdso != 0 && s.vdso < s.mmap_top, "vDSO {:#x} not below the mmap base {:#x}", s.vdso, s.mmap_top);
        let end = image_end(prog, e, s);
        if brk_random {
            let from = if prog == Prog::StaticPie { end } else { end + PAGE };
            kassert!(s.brk % PAGE == 0 && s.brk >= from && s.brk < from + (1 << 30), "break {:#x}, image end {end:#x}", s.brk);
        } else {
            kassert!(s.brk == end, "break {:#x}, want {end:#x} (randomize_va_space below 2)", s.brk);
        }
        match prog {
            Prog::StaticPie => {
                kassert!(s.rsp % 16 == 0 && s.rsp < s.stack_end && s.stack_end - s.rsp < 4 * PAGE, "rsp {:#x}, stack end {:#x}", s.rsp, s.stack_end);
                kassert!(s.interp_base == 0, "AT_BASE {:#x} without an interpreter", s.interp_base);
            }
            Prog::DynamicPie => {
                let base = load::ELF_ET_DYN_BASE & !(PAGE - 1);
                kassert!(s.bias % PAGE == 0 && s.bias >= base && s.bias < base + (1 << 40), "program bias {:#x}", s.bias);
                kassert!(s.interp_base != 0 && s.interp_base < s.mmap_top && s.mmap_top - s.interp_base < (4 << 20), "AT_BASE {:#x}: the loader right below the mmap base {:#x}", s.interp_base, s.mmap_top);
            }
        }
    }
    kassert!((1..v.len()).all(|i| v[i].random != v[0].random), "AT_RANDOM repeated");
    Ok(())
}

/// Linux's fixed layout (`setarch -R`): every run the same and at Linux's addresses.
fn fixed(prog: Prog, e: &elf::Elf, v: &[Seen]) -> TestResult {
    let mut first = v[0].clone();
    for s in &v[1..] {
        first.random.clone_from(&s.random);
        kassert!(*s == first, "two fixed layouts differ: {s:x?} and {first:x?}");
    }
    let s = &v[0];
    kassert!(s.stack_end == TOP, "stack end {:#x}", s.stack_end);
    kassert!(s.mmap_top == 0x7fff_f7ff_f000, "mmap base {:#x}", s.mmap_top);
    kassert!(s.brk == image_end(prog, e, s), "break {:#x}", s.brk);
    if prog == Prog::DynamicPie {
        kassert!(s.bias == 0x5555_5555_4000, "a gcc PIE at ELF_ET_DYN_BASE: {:#x}", s.bias);
    }
    kassert!((1..v.len()).all(|i| v[i].random != v[0].random), "AT_RANDOM repeated with ADDR_NO_RANDOMIZE");
    Ok(())
}

fn random_layouts(prog: Prog) -> TestResult {
    let (v, e) = runs(prog, 0)?;
    in_linux_ranges(prog, &e, &v, true)?;
    kassert!(all_differ(&v, |s| s.stack_end) && all_differ(&v, |s| s.mmap_top) && all_differ(&v, |s| s.vdso) && all_differ(&v, |s| s.brk), "repeated places: {v:x?}");
    match prog {
        Prog::StaticPie => kassert!(all_differ(&v, |s| s.rsp) && all_differ(&v, |s| s.bias), "repeated rsp or base: {v:x?}"),
        Prog::DynamicPie => kassert!(all_differ(&v, |s| s.bias) && all_differ(&v, |s| s.interp_base), "repeated program or loader base: {v:x?}"),
    }
    Ok(())
}

ktest!("ab.aslr.differs", Safe, differs);
fn differs() -> TestResult {
    random_layouts(Prog::StaticPie)?;
    if let Err(fail) = link_libs() {
        return fail;
    }
    random_layouts(Prog::DynamicPie)
}

ktest!("ab.aslr.off", Safe, off);
fn off() -> TestResult {
    for prog in [Prog::StaticPie, Prog::DynamicPie] {
        if prog == Prog::DynamicPie
            && let Err(fail) = link_libs()
        {
            return fail;
        }
        let (v, e) = runs(prog, ADDR_NO_RANDOMIZE)?;
        fixed(prog, &e, &v)?;
    }
    Ok(())
}

const VA: &str = "/proc/sys/kernel/randomize_va_space";

fn set_va(v: &str) -> Result<(), String> {
    vfs::root_ns().write_file(VA, v.as_bytes(), Some(0)).map(|_| ()).map_err(|e| format!("write {v} to {VA}: errno {e}"))
}

/// What each value of the sysctl does for the next starts: 0 the fixed layout, 1 and -1 all but the break, 2
/// everything.
fn sysctl_cases() -> TestResult {
    if let Err(fail) = link_libs() {
        return fail;
    }
    for prog in [Prog::StaticPie, Prog::DynamicPie] {
        set_va("0")?;
        let (v, e) = runs(prog, 0)?;
        fixed(prog, &e, &v)?;
        for va in ["1", "-1"] {
            set_va(va)?;
            let (v, e) = runs(prog, 0)?;
            // The break right after the image (checked there): it moves only with a dynamic PIE's base.
            in_linux_ranges(prog, &e, &v, false)?;
            kassert!(all_differ(&v, |s| s.stack_end) && all_differ(&v, |s| s.mmap_top), "randomize_va_space {va}: {v:x?}");
        }
        set_va("2")?;
        let (v, e) = runs(prog, 0)?;
        in_linux_ranges(prog, &e, &v, true)?;
        kassert!(all_differ(&v, |s| s.brk), "randomize_va_space 2: the break repeats: {v:x?}");
    }
    Ok(())
}

ktest!("ab.aslr.sysctl", Safe, sysctl);
fn sysctl() -> TestResult {
    let before = aslr::va_space();
    let r = sysctl_cases();
    aslr::set_va_space(before);
    r
}

const RND_BITS: &str = "/proc/sys/vm/mmap_rnd_bits";

fn set_bits(v: &str) -> Result<(), String> {
    vfs::root_ns().write_file(RND_BITS, v.as_bytes(), Some(0)).map(|_| ()).map_err(|e| format!("write {v} to {RND_BITS}: errno {e}"))
}

/// Pages a draw of `bits` can move the mmap base and a dynamic PIE's base, as an address offset.
fn rnd_span(bits: u32) -> u64 {
    ((1u64 << bits) - 1) << 12
}

/// `vm.mmap_rnd_bits` 32 reaches the next starts: the mmap base and a dynamic PIE's base spread over 16 TiB, so
/// in 2 * RUNS starts one lands outside the 1 TiB that 28 bits allow (each does with 15/16).
fn rnd_bits_cases() -> TestResult {
    if let Err(fail) = link_libs() {
        return fail;
    }
    set_bits("32")?;
    let (mut v, e) = runs(Prog::DynamicPie, 0)?;
    v.extend(runs(Prog::DynamicPie, 0)?.0);
    let (lo, hi) = (aslr::mmap_base(rnd_span(32), crate::STACK_SIZE, true), aslr::mmap_base(0, crate::STACK_SIZE, true));
    let floor28 = aslr::mmap_base(rnd_span(28), crate::STACK_SIZE, true);
    let base = load::ELF_ET_DYN_BASE & !(PAGE - 1);
    for s in &v {
        kassert!((lo..=hi).contains(&s.mmap_top), "mmap base {:#x} outside {lo:#x}..={hi:#x} with 32 bits", s.mmap_top);
        kassert!(s.bias >= base && s.bias <= base + rnd_span(32), "program bias {:#x} with 32 bits", s.bias);
    }
    kassert!(v.iter().any(|s| s.mmap_top < floor28), "32 bits: every mmap base inside the 28-bit range: {v:x?}");
    kassert!(v.iter().any(|s| s.bias > base + rnd_span(28)), "32 bits: every program base inside the 28-bit range: {v:x?}");
    set_bits("28")?;
    let (v, _) = runs(Prog::DynamicPie, 0)?;
    in_linux_ranges(Prog::DynamicPie, &e, &v, true)
}

ktest!("ab.aslr.rnd_bits", Safe, rnd_bits);
fn rnd_bits() -> TestResult {
    let before = aslr::rnd_bits();
    let r = rnd_bits_cases();
    let back = aslr::set_rnd_bits(before.into());
    r?;
    kassert!(back, "mmap_rnd_bits {before} not restored");
    Ok(())
}

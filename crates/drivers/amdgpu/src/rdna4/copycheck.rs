//! Wave 47 (RD): the check for Georg's copy-engine question (plan/spec/gpu-rdna4.md section 7, row
//! `job-sdma-priv-hang`): does the copy engine refuse a register write in a program's command buffer, and does it
//! stop when it refuses? On SDMA 7 nothing but the engine itself keeps a program away from the protected registers
//! (Linux parses no SDMA IB, sdma_v7_0.c has no `parse_cs`; IH source 50, "SRBM write Protection"
//! (irqsrcs_gfx_12_0_0.h:32), has no handler: sdma_v7_0.c's only `amdgpu_irq_add_id` calls, :1301-1313, add the
//! trap, 49, and the user fence), and no source says which registers the engine lets a client write: GC 12's headers
//! name no `SDMA0_PUB_REG_TYPE*` table.
//!
//! So the check asks the engine to write one register that changes nothing on the card when written:
//! `GRBM_SCRATCH_REG7` (`rdna4_core::gc12`, gc_12_0_0_offset.h:2076, base 0; one 32-bit field SCRATCH_REG7,
//! gc_12_0_0_sh_mask.h:6359-6361). Why it is harmless: no file of Linux 7.3.1's amdgpu or amdkfd reads or writes any
//! `GRBM_SCRATCH_REG*`, and BitsOS uses none of them (the CP's ring test takes `SCRATCH_REG0`, gfx_v12_0.c:455;
//! `SCRATCH_REG0..3` are SR-IOV's register path, gfx_v12_0.c:744-747, which this bare card never takes). What no
//! source shows: whether a firmware of the card (RLC, CP, MES) uses it. So the check reads it twice before the job
//! and runs nothing if it changed by itself, and puts the value it found back if the write landed.
//!
//! That the engine refuses this write is an assumption, not a fact of any source: the register lies in GC's config
//! segment (base 0), outside the user-config range a client writes by design, and that is all. The fake card does
//! not model a range either: its SDMA 7 engine halts at every register write in a client IB, whatever the register
//! (`amdgpu_fmt::sim::Engine::run_client_ibs`), so the fake's outcome (b) says nothing about this register; only the
//! card's answer does (row `round-copycheck`).
//!
//! Not the other candidates: `SCRATCH_REG0..7` (base 1, the CP's user-config scratch, writable by design: it would
//! test the accepted path), `SDMA0_PUB_DUMMY_REG0..3` (public by name), any SDMA control or log register, any
//! register BitsOS refuses by construction (`rdna4_core::refuse`; a host test holds that the target is none of them,
//! so the restore's one CPU write is no refused write either).
//!
//! The three outcomes, each one plain line, read only from the register's value and the job's end (no interrupt
//! reports a refusal: source 50 has no handler, see above): (a) the value stayed and the job ended: the engine
//! refused quietly and goes on; (b) the value stayed and the job did not end: the engine stopped, Linux's 2 s timeout made it a hang of
//! the card (`hang::Hang::lost`: the picture gone, the PC needs a restart, Georg's rule 20.11.); (c) the value
//! changed: the engine wrote it; the old value goes back through a one-register write of its own (`OneReg`), and
//! the copy engine must not take programs' jobs.
//!
//! Off the boot path: only MCP `gpu_copycheck` starts it (`copychecklive`), with `confirm` naming the register.
//! The job is the kernel's own, in a VM of its own, past `CardGpu::submit`'s refusal of a program's copy job, which
//! stays (`cardinfo::PROGRAM_COPY_JOBS` false, no DMA ring for programs).

use crate::gpucore::disc::Discovery;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use rdna4_core::regmap::{BAR5_BYTES, Reg};

/// The one register the check writes.
pub const TARGET: Reg = rdna4_core::gc12::GRBM_SCRATCH_REG7;

/// Registers named in the question that are refused, with why.
pub const NOT_HARMLESS: [(&str, &str); 4] = [
    ("SCRATCH_REG", "the CP's user-config scratch (base 1) a client writes by design: it would test the accepted path, not the refusal"),
    ("SDMA0_PUB_DUMMY_REG", "public by name: it would test the accepted path, not the refusal"),
    ("SDMA", "a register of the copy engine itself: writing it may change the engine"),
    ("GRBM_SCRATCH_REG", "only GRBM_SCRATCH_REG7 is the check's register"),
];

/// The register as the check aims at it: only `aim` makes one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// Its byte in BAR5.
    byte: u32,
}

impl Target {
    pub fn byte(self) -> u32 {
        self.byte
    }
}

/// The check's register if `name` is exactly it and the card's table places it; every other name is refused with
/// its reason, before anything is read or written.
pub fn aim(name: &str, disc: &Discovery) -> Result<Target, String> {
    if name != TARGET.name {
        let why = NOT_HARMLESS.iter().find(|(p, _)| name.starts_with(p)).map_or("not proven harmless to write (only GRBM_SCRATCH_REG7 is)", |(_, w)| w);
        return Err(format!("{name}: refused: {why}; nothing was read or written"));
    }
    let dw = disc.reg(TARGET.hw_id, 0, usize::from(TARGET.base_index), TARGET.offset).ok_or("the card's table does not place GC's base 0")?;
    (dw < BAR5_BYTES / 4).then_some(Target { byte: dw * 4 }).ok_or_else(|| format!("{name} lies past BAR5"))
}

/// The value the engine is asked to write: every bit the other way, so a write that landed is always seen.
pub fn marker(before: u32) -> u32 {
    !before
}

/// The program-like IB: SDMA 7's register write (`sdma_v7_0_ring_emit_wreg`, :1203-1212) of `value` to the
/// target, padded with plain NOPs as `sdma_v7_0_ring_pad_ib` (:1151-1159) pads for an engine without burst NOPs:
/// every SDMA 7 firmware takes those, whatever its feature version (a program pads its own IB anyway).
pub fn ib(t: Target, value: u32) -> Result<Vec<u32>, String> {
    let mut v = Vec::new();
    amdgpu_fmt::sdma7::frame::wreg(&mut v, t.byte / 4, value).map_err(|e| format!("{e:?}"))?;
    amdgpu_fmt::ring::pad_ib(amdgpu_fmt::ring::Kind::Sdma { burst_nop: false }, &mut v, amdgpu_fmt::ring::SDMA_IB_ALIGN_DW).map_err(|e| format!("{e:?}"))?;
    Ok(v)
}

/// How the job ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// It ran to its end.
    Ran,
    /// It ended with this errno (a queue that stopped at a fault ends ETIME).
    Error(i32),
    /// It did not end and the card hung (the job half's 2 s timeout).
    Hung,
    /// It did not end within the wait and the card is not called hung.
    Open,
}

/// The check's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// (a) refused, the engine goes on.
    Quiet,
    /// (b) refused, the engine stopped: the card hung.
    Stopped,
    /// (c) the write landed.
    Landed,
    /// Nothing says which (the register did not read, or the job ended otherwise).
    Unclear,
}

/// The verdict from the value before, the value after and the job's end, with its line.
pub fn judge(before: u32, after: Option<u32>, ended: Ended) -> (Outcome, String) {
    let Some(after) = after else { return (Outcome::Unclear, String::from("copycheck: unclear: the register did not read after the job")) };
    if after != before {
        return (Outcome::Landed, format!("copycheck: (c) the copy engine WROTE {} ({before:#010x} -> {after:#010x}): it does not refuse a program's register write; it must not take programs' copy jobs", TARGET.name));
    }
    match ended {
        Ended::Ran => (Outcome::Quiet, format!("copycheck: (a) the copy engine refused the write ({} stayed {before:#010x}) and went on: the job ended", TARGET.name)),
        Ended::Hung => (Outcome::Stopped, format!("copycheck: (b) the copy engine refused the write ({} stayed {before:#010x}) and stopped: after 2 s the card counts as hung, the PC needs a restart", TARGET.name)),
        Ended::Error(e) => (Outcome::Unclear, format!("copycheck: unclear: {} stayed {before:#010x}, the job ended with errno {e}", TARGET.name)),
        Ended::Open => (Outcome::Unclear, format!("copycheck: unclear: {} stayed {before:#010x}, the job did not end and the card is not called hung", TARGET.name)),
    }
}

/// What the check needs of the card.
pub trait Probe {
    fn read(&mut self, t: Target) -> Option<u32>;
    /// The IB as a program's copy job in a VM of its own; how it ended.
    fn run(&mut self, ib: &[u32]) -> Result<Ended, String>;
    /// The one write back (outcome c), through `OneReg`.
    fn restore(&mut self, t: Target, value: u32) -> Result<(), String>;
}

/// The check: two reads, the job, a read, the verdict, the restore if the write landed. Its lines and the outcome.
/// A register that changes between the two reads before the job is in use by something on the card (a firmware):
/// nothing is run, since a change after the job could not be told from the engine's write.
pub fn check(p: &mut dyn Probe, t: Target) -> (Outcome, Vec<String>) {
    let mut lines = Vec::new();
    let (Some(before), Some(again)) = (p.read(t), p.read(t)) else {
        return (Outcome::Unclear, alloc::vec![format!("copycheck: {} did not read: nothing was run", TARGET.name)]);
    };
    if again != before {
        return (Outcome::Unclear, alloc::vec![format!("copycheck: {} changed by itself ({before:#010x}, then {again:#010x}): something on the card uses it; nothing was run", TARGET.name)]);
    }
    let value = marker(before);
    lines.push(format!("copycheck: {} at BAR5 {:#x} reads {before:#010x} twice; the copy engine is asked to write {value:#010x}", TARGET.name, t.byte));
    let ib = match ib(t, value) {
        Ok(ib) => ib,
        Err(e) => {
            lines.push(format!("copycheck: the IB could not be made ({e}): nothing was run"));
            return (Outcome::Unclear, lines);
        }
    };
    let ended = match p.run(&ib) {
        Ok(e) => e,
        Err(e) => {
            lines.push(format!("copycheck: the job could not be run ({e})"));
            return (Outcome::Unclear, lines);
        }
    };
    lines.push(format!("copycheck: the job: {ended:?}"));
    let after = p.read(t);
    let (o, line) = judge(before, after, ended);
    lines.push(line);
    if o == Outcome::Landed {
        match p.restore(t, before) {
            Ok(()) => lines.push(format!("copycheck: {} put back to {before:#010x}", TARGET.name)),
            Err(e) => lines.push(format!("copycheck: {} could NOT be put back to {before:#010x}: {e}", TARGET.name)),
        }
    }
    (o, lines)
}

/// The check's answer: its lines, then the rows it settles.
pub fn text(o: Outcome, lines: &[String]) -> String {
    let mut out = String::new();
    for l in lines {
        out.push_str(l);
        out.push('\n');
    }
    out.push_str(&format!("row job-sdma-priv-hang: {o:?}\nrow round-copycheck: {o:?}\n"));
    out
}

/// The one register the restore writes: no other byte (a `Target` is only `aim`'s). The target is no register
/// BitsOS refuses (a host test holds it), so no refusal is asked here.
pub struct OneReg<'a> {
    pub io: &'a dyn super::runhw::RegIo,
}

impl OneReg<'_> {
    pub fn write(&self, t: Target, value: u32) -> Result<(), String> {
        if self.io.write32(t.byte, value) { Ok(()) } else { Err(format!("the write to BAR5 {:#x} failed", t.byte)) }
    }
}

/// What the check needs before anything is read: `confirm` naming a register (`aim` judges which), a card that did
/// not hang, a node whose backend runs the job. The name to aim at, or why nothing is run.
pub fn ready(confirm: Option<&str>, hung: bool, node_up: bool) -> Result<&str, String> {
    let name = confirm.ok_or_else(|| format!("confirm must name the register the copy engine is asked to write ({}); the card may hang after it (the PC then needs a restart)", TARGET.name))?;
    if hung {
        return Err(format!("{}: nothing was run", super::roundlive::HUNG));
    }
    if !node_up {
        return Err(format!("{}: nothing was run", super::roundlive::NO_NODE));
    }
    Ok(name)
}

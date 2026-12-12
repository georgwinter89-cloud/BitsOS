//! Wave 46 (DU): the stage `dmub`'s accesses in Linux's order (`dmubstage` says what and why): the support check,
//! the reset twice around the memory, the windows, the mailboxes, the boot options, the release, the wait. Every
//! `REG_UPDATE` of Linux's is a read and a write here as it is on Linux's bus.

use super::dmubfw::{self, Layout};
use super::dmubregs::{CW, DmubRegs, INBOX1, OUTBOX0, OUTBOX1, POINTERS, REGION5, REGION6, TOP_ENABLE as ENABLE, TOP_MASK, TOPS};
use super::dmubstage::Plan;
use super::ring14;
use super::stage::{Session, Stop, read, stop};
use crate::gpucore::psp::{Bound, Cond, Hw};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use dcn401_regs::Reg;
use dcn401_regs::dcn_4_1_0::{self as d, f};

/// The DMUB's address of each window the driver sets up (`DMUB_CW3_BASE` .. `DMUB_CW6_BASE`, `DMUB_REGION5_BASE`,
/// dmub_srv.c:83-88) and `TRACE_BUFFER_ENTRY_OFFSET` (dmub_cmd.h:163).
const CW_BASE: [u32; 4] = [0x6300_0000, 0x6400_0000, 0x6500_0000, 0x6600_0000];
const REGION5_BASE: u32 = 0xA000_0000;
const TRACE_ENTRY: u32 = 16;
/// The windows of CW3..CW6 (`dmub_srv_hw_init`, dmub_srv.c:877-905).
const CW_WINDOW: [usize; 4] = [dmubfw::VBIOS, dmubfw::W_MAILBOX, dmubfw::TRACE, dmubfw::FW_STATE];
/// `dmub_srv_wait_for_auto_load(dmub_srv, 100000)`: `i` from 0 to 100000 in steps of 100, a read each.
pub const STEP_US: u64 = 100;
pub const READS: u32 = 100_000 / STEP_US as u32 + 1;
/// `dmub_fw_boot_status`'s dal_fw and mailbox_rdy (dmub_cmd.h:1086-1100); hw_power_init_done is bit 7.
pub const READY: u32 = 0x3;
/// `dmub_fw_boot_options.skip_phy_init_panel_sequence` (dmub_cmd.h:1204).
const SKIP_PANEL: u32 = 1 << 5;

/// A register's BAR5 byte: every register this file names is in the stage's table (`DmubRegs::from`).
fn at(r: &DmubRegs, reg: Reg) -> Result<u32, Stop> {
    r.byte(reg).ok_or_else(|| stop("unerwarteter Fehler", format!("{} is no register of the stage dmub", reg.name)))
}

fn put(hw: &mut dyn Hw, byte: u32, value: u32) -> Result<(), Stop> {
    if hw.reg_write(byte, value) { Ok(()) } else { Err(stop("ein Schreibzugriff war nicht erlaubt", format!("the write of {value:#010x} to {byte:#x} was refused"))) }
}

/// Linux's `REG_UPDATE`: the register read, the field changed, the value written.
fn update(hw: &mut dyn Hw, byte: u32, change: impl Fn(u32) -> u32) -> Result<(), Stop> {
    let v = read(hw, byte)?;
    put(hw, byte, change(v))
}

fn mem(hw: &mut dyn Hw, mc: u64, data: &[u8]) -> Result<(), Stop> {
    if hw.mem_write(mc, data) { Ok(()) } else { Err(stop("Speicher der Karte lässt sich nicht beschreiben", format!("{} bytes at mc {mc:#x}", data.len()))) }
}

/// The stage on the card. `s.dmub.tried` is set at the first write.
#[inline(never)]
pub fn run(s: &mut Session, hw: &mut dyn Hw, out: &mut Vec<String>) -> Result<(), Stop> {
    let p = s.dmub.plan.take().unwrap_or_else(|| Err(stop("unerwarteter Fehler", "the stage dmub was not prepared")))?;
    out.extend(p.lines.iter().cloned());
    let r = &p.regs;
    let pipe = read(hw, at(r, d::CC_DC_PIPE_DIS)?)?;
    if f::CC_DC_PIPE_DIS__DC_DMCUB_ENABLE.get(pipe) == 0 {
        // amdgpu_dm_dmub.c:180-183: "DMUB unsupported on ASIC", and the display starts without it.
        (s.dmub.passed, s.dmub.unsupported) = (true, true);
        out.push(format!("dmub: CC_DC_PIPE_DIS {pipe:#010x}: DC_DMCUB_ENABLE 0, the DMUB is fused off; Linux starts the display without it, nothing written"));
        return Ok(());
    }
    reset(s, hw, &p)?;
    memory(hw, &p)?;
    reset(s, hw, &p)?;
    windows(hw, &p)?;
    mailboxes(hw, &p)?;
    release(hw, &p)?;
    match wait(hw, at(r, d::DMCUB_SCRATCH0)?)? {
        Wait::Ready(v, n) => {
            out.push(format!("dmub: SCRATCH0 {v:#010x} after {n} reads {STEP_US} us apart: firmware {}, mailbox ready", if v & 1 != 0 { "DAL" } else { "?" }));
            (s.dmub.passed, s.dmub.ready) = (true, Some((v, n)));
        }
        // amdgpu_dm_dmub.c:252-254: Linux warns and goes on (Georg 21.11., row `dmub-stop`). Nothing later may take
        // the DMUB as running: no command goes to it, and `not_ready` says so to whoever asks.
        Wait::NotReady(last) => {
            klog::event!(Warn, "gx", "rdna4.dmub.not_ready", last = klog::Hex(u64::from(last)), reads = READS; "the DMUB did not say ready within Linux's bound; the start goes on without it, as Linux");
            out.push(format!("dmub: SCRATCH0 {last:#010x} after {READS} reads {STEP_US} us apart: the DMUB did not say ready; the start goes on without it, as Linux (amdgpu_dm_dmub.c:252-254)"));
            (s.dmub.passed, s.dmub.ready, s.dmub.not_ready) = (true, None, Some(last));
        }
    }
    Ok(())
}

/// `dmub_dcn401_reset` (:69-125) on a DMUB that does not run: a running one needs GPINT STOP_FW, a DMUB command
/// this stage never sends, and is refused before any write.
fn reset(s: &mut Session, hw: &mut dyn Hw, p: &Plan) -> Result<(), Stop> {
    let r = &p.regs;
    let (cntl, cntl2) = (read(hw, at(r, d::DMCUB_CNTL)?)?, read(hw, at(r, d::DMCUB_CNTL2)?)?);
    let enabled = f::DMCUB_CNTL__DMCUB_ENABLE.get(cntl) != 0;
    if enabled && f::DMCUB_CNTL2__DMCUB_SOFT_RESET.get(cntl2) == 0 {
        return Err(stop(
            "das Steuerprogramm der Anzeige läuft schon: erst den Rechner ganz ausschalten",
            format!("DMCUB_CNTL {cntl:#010x}, DMCUB_CNTL2 {cntl2:#010x}: the DMUB runs; Linux stops it with GPINT STOP_FW (dmub_dcn401.c:79-97), a DMUB command BitsOS does not send"),
        ));
    }
    s.dmub.tried = true;
    if enabled {
        update(hw, at(r, d::DMCUB_CNTL2)?, |v| v | f::DMCUB_CNTL2__DMCUB_SOFT_RESET.mask)?;
        hw.delay_us(1);
        update(hw, at(r, d::DMCUB_CNTL)?, |v| v & !f::DMCUB_CNTL__DMCUB_ENABLE.mask)?;
    }
    for top in TOPS {
        update(hw, at(r, top)?, |v| v & !ENABLE)?;
    }
    for ptr in POINTERS.into_iter().chain([d::DMCUB_SCRATCH0, d::DMCUB_GPINT_DATAIN1]) {
        put(hw, at(r, ptr)?, 0)?;
    }
    Ok(())
}

/// amdgpu_dm_dmub.c:207-232: the BSS part (none in this card's file), the VBIOS, zeros where the DMUB keeps state.
fn memory(hw: &mut dyn Hw, p: &Plan) -> Result<(), Stop> {
    let win = |w: usize| p.bo_mc + u64::from(p.layout.base[w]);
    if !p.bss.is_empty() {
        mem(hw, win(dmubfw::BSS), &p.bss)?;
    }
    mem(hw, win(dmubfw::VBIOS), &p.vbios)?;
    for w in [dmubfw::W_MAILBOX, dmubfw::TRACE, dmubfw::FW_STATE, dmubfw::SHARED_STATE] {
        let bytes = u64::from(p.layout.size(w));
        ring14::zero(hw, win(w), bytes).map_err(|_| stop("Speicher der Karte lässt sich nicht beschreiben", format!("{bytes} zero bytes at mc {:#x}", win(w))))?;
    }
    Ok(())
}

fn offset(hw: &mut dyn Hw, p: &Plan, lo: Reg, hi: Reg, w: usize) -> Result<(), Stop> {
    let mc = p.bo_mc + u64::from(p.layout.base[w]);
    put(hw, at(&p.regs, lo)?, mc as u32)?;
    put(hw, at(&p.regs, hi)?, (mc >> 32) as u32)
}

/// `dmub_dcn401_setup_windows` (:208-262): CW3 to CW6, REGION5 over CW5's window, REGION6 over the shared state.
fn windows(hw: &mut dyn Hw, p: &Plan) -> Result<(), Stop> {
    let l: &Layout = &p.layout;
    for (i, [lo, hi, base]) in CW.into_iter().enumerate() {
        let w = CW_WINDOW[i];
        offset(hw, p, lo, hi, w)?;
        put(hw, at(&p.regs, base)?, CW_BASE[i])?;
        put(hw, at(&p.regs, TOPS[i + 1])?, ((CW_BASE[i] + l.size(w)) & TOP_MASK) | ENABLE)?;
        if w == dmubfw::TRACE {
            offset(hw, p, REGION5[0], REGION5[1], w)?;
            put(hw, at(&p.regs, REGION5[2])?, ((l.size(w) - 1) & TOP_MASK) | ENABLE)?;
        }
    }
    offset(hw, p, REGION6[0], REGION6[1], dmubfw::SHARED_STATE)?;
    put(hw, at(&p.regs, REGION6[2])?, ((l.size(dmubfw::SHARED_STATE) - 1) & TOP_MASK) | ENABLE)
}

/// outbox0 over the trace buffer past its head, inbox1 and outbox1 halving the mailbox window (dmub_srv.c:886-927),
/// then the two interrupt enables (`dmub_dcn401_enable_reg_inbox0_rsp_int`, `_outbox0_rdy_int`, :646, :675).
fn mailboxes(hw: &mut dyn Hw, p: &Plan) -> Result<(), Stop> {
    let r = &p.regs;
    let trace = p.layout.size(dmubfw::TRACE);
    let rb = dmubfw::RB_SIZE;
    for (regs, base, size) in [(OUTBOX0, REGION5_BASE + TRACE_ENTRY, trace - TRACE_ENTRY), (INBOX1, CW_BASE[1], rb), (OUTBOX1, CW_BASE[1] + rb, rb)] {
        put(hw, at(r, regs[0])?, base)?;
        put(hw, at(r, regs[1])?, size)?;
    }
    update(hw, at(r, d::HOST_INTERRUPT_CSR)?, |v| v | f::HOST_INTERRUPT_CSR__HOST_REG_INBOX0_RSP_INT_EN.mask)?;
    update(hw, at(r, d::HOST_INTERRUPT_CSR)?, |v| v | f::HOST_INTERRUPT_CSR__HOST_REG_OUTBOX0_RDY_INT_EN.mask)
}

/// The boot options (`dmub_dcn401_enable_dmub_boot_options` :386 with every hw_param 0 as dm_dmub_hw_init leaves
/// them; `_skip_dmub_panel_power_sequence` :396 with skip 0), then `dmub_dcn401_reset_release` (:128-134):
/// MMHUBBUB's DMUIF out of reset, SCRATCH15 the PSP version of a DMCU this display has none of, the DMUB enabled
/// with its trace port, its soft reset released.
fn release(hw: &mut dyn Hw, p: &Plan) -> Result<(), Stop> {
    let r = &p.regs;
    put(hw, at(r, d::DMCUB_SCRATCH14)?, 0)?;
    update(hw, at(r, d::DMCUB_SCRATCH14)?, |v| v & !SKIP_PANEL)?;
    update(hw, at(r, d::MMHUBBUB_SOFT_RESET)?, |v| v & !f::MMHUBBUB_SOFT_RESET__DMUIF_SOFT_RESET.mask)?;
    put(hw, at(r, d::DMCUB_SCRATCH15)?, 0)?;
    update(hw, at(r, d::DMCUB_CNTL)?, |v| v | f::DMCUB_CNTL__DMCUB_ENABLE.mask | f::DMCUB_CNTL__DMCUB_TRACEPORT_EN.mask)?;
    update(hw, at(r, d::DMCUB_CNTL2)?, |v| v & !f::DMCUB_CNTL2__DMCUB_SOFT_RESET.mask)
}

/// What SCRATCH0 said by the end of the wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// The value and the read that showed it.
    Ready(u32, u32),
    /// The last value after `READS` reads.
    NotReady(u32),
}

/// `dmub_srv_wait_for_auto_load` (dmub_srv.c:1075-1097): SCRATCH0 until dal_fw and mailbox_rdy (DCN 4.01 has no
/// `is_hw_powered_up`, so the power is taken as on: spec row `dmub-power`), a read every 100 us, at most `READS`
/// reads. A read that fails stops the stage; a DMUB that never says ready is the caller's to report.
pub fn wait(hw: &mut dyn Hw, byte: u32) -> Result<Wait, Stop> {
    let cond = Cond::Masked { mask: READY, value: READY };
    hw.wait_begin(byte, cond, Bound::Reads(READS));
    let mut got = Wait::NotReady(0);
    for n in 1..=READS {
        match read(hw, byte) {
            Ok(v) if cond.met(v) => {
                got = Wait::Ready(v, n);
                break;
            }
            Ok(v) => got = Wait::NotReady(v),
            Err(e) => {
                hw.wait_end();
                return Err(e);
            }
        }
        hw.delay_us(STEP_US);
    }
    hw.wait_end();
    Ok(got)
}

//! Wave 50 (PM): the stage `late`, Linux's `amdgpu_device_ip_late_init` (amdgpu_device.c:2742-2815) after the
//! blocks' start, as far as it reaches this card's registers, in Linux's order (the trace's section late, init.txt
//! 9823-9950; `rdna4_core::cg12` holds each step's arithmetic):
//!
//! | Linux | what |
//! |---|---|
//! | `amdgpu_fence_driver_hw_init`, the copy engines' part (sdma_v7_0.c:1528-1544) | SDMA0/1_CNTL read, TRAP_ENABLE written into it |
//! | `soc24_common_late_init` (soc24.c:402-424) | the self-ring aperture at the doorbell BAR's address |
//! | `gmc_v12_0_late_init` (gmc_v12_0.c:676-686) | the fault interrupts of MMHUB's 16 contexts, then GFXHUB's |
//! | `amdgpu_device_set_cg_state(GATE)`: soc24 common, gmc, gfx | HDP_SD; MMHUB's and ATHUB's medium grain (a write only where it changes); the graphics block's coarse and medium grain, repeater, SRAM and perf gating and the GUI-idle interrupts, under the RLC's safe mode |
//! | `amdgpu_device_set_pg_state(GATE)`: soc24 common, gfx | LSDMA's memory power gating; GC 12's GFXOFF request dropped (`gfxoff`, no bus access) |
//!
//! What Linux's late init does besides and this stage does not:
//! - the end-of-pipe enables of the gfx and compute pipes (init.txt 9817-9822) are the rung `eop-on` of
//!   `ringtest`, which this stage stands on (and KFD's CPC_INT_CNTL, 9811-9816, is no part of BitsOS);
//! - `smu_late_init`'s two table transfers (init.txt 9894-9907): the OverDrive table (`smu_v14_0_2_set_default_od_settings`,
//!   smu_v14_0_2_ppt.c:2357) stays unread (Georg: OverDrive stays refused), and `smu_v14_0_2_get_unique_id`'s metrics
//!   read serves nothing here (the thermal taker reads the same table at run time); `smu_handle_task(AUTO,
//!   COMPLETE_INIT)` sends nothing on this card, and BitsOS sends no Set*ByFreq at all (rows `late-od-table`,
//!   `late-smu`);
//! - `amdgpu_device_enable_mgpu_fan_boost`: only with two or more dGPUs bound, and SetMGpuFanBoostLimitRpm stays on
//!   the never list.
//!
//! Its place is after `ringtest` (row `late-order`): Linux runs its IB tests 2 s after the late init, BitsOS's rungs
//! run before it, and the late init's first part (the end-of-pipe enables) is in them. Once in a boot; a stop
//! after the first write leaves what was written (a second run is refused), but never the RLC in its safe mode:
//! a stop inside it writes the exit first (`gfx`). What a half-way stop can leave changed is the table's order up
//! to the step that stopped (row `late-gating`).

use super::gfxoff::GfxOff;
use super::guard::Allow;
use super::nb::Io;
use super::nbregs::NbRegs;
use super::stage::{Ctx, Session, Stage, Stop, stop};
use crate::gpucore::psp::{self, Cond};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use rdna4_core::cg12 as c;
use rdna4_core::nbreg::member;
use rdna4_core::regmap::Reg;
use rdna4_core::{gc12ring, hub41, sdma7};

/// The late stage in this boot, and the card's GFXOFF for the boot (made with the session).
pub struct State {
    pub tried: bool,
    pub passed: bool,
    /// What the gating left in RLC_CGTT_MGCG_OVERRIDE (the journal's 30 s event says it).
    pub override_now: Option<u32>,
    /// The RLC did not end its safe mode's handshake within Linux's reads (Linux goes on silently; this says it).
    pub safe_mode_late: bool,
    /// The card's GFXOFF, made by the first that needs it (the Reload hook before this stage, or the stage).
    gfxoff: Option<Arc<GfxOff>>,
    /// The Reload hook for it is registered (`livepm`, once per boot).
    pub hooked: bool,
    /// The doorbell BAR (address, bytes) the self-ring aperture was given: its rule in the protocol (`messproto`).
    pub doorbells: Option<(u64, u64)>,
}

impl Default for State {
    fn default() -> State {
        State::new()
    }
}

impl State {
    pub const fn new() -> State {
        State { tried: false, passed: false, override_now: None, safe_mode_late: false, gfxoff: None, hooked: false, doorbells: None }
    }

    /// The card's GFXOFF (one for the boot).
    pub fn gfxoff(&mut self) -> Arc<GfxOff> {
        self.gfxoff.get_or_insert_with(|| Arc::new(GfxOff::new())).clone()
    }

    /// GFXOFF if it exists: before the late stage nothing can have allowed it.
    pub fn gfxoff_if_made(&self) -> Option<&Arc<GfxOff>> {
        self.gfxoff.as_ref()
    }

    pub fn describe(&self) -> String {
        let gating = match (self.passed, self.tried) {
            (true, _) => format!("late init done (clock gating on, RLC_CGTT_MGCG_OVERRIDE {:#x}{})", self.override_now.unwrap_or(0), if self.safe_mode_late { ", the RLC's safe mode answered late" } else { "" }),
            (false, true) => String::from("late init stopped half-way (not again in this boot)"),
            (false, false) => String::from("late init not run"),
        };
        format!("{gating}; {}", self.gfxoff.as_ref().map_or(String::from("gfxoff: never allowed in this boot"), |g| g.describe()))
    }
}

pub fn is_mine(stage: Stage) -> bool {
    stage == Stage::Late
}

/// The stage's order: once, after `ringtest` set the end-of-pipe enables and with both copy engines up.
pub fn order(s: &Session) -> Result<(), Stop> {
    if s.late.passed {
        return Err(stop("das Energiesparen der Karte ist schon eingeschaltet", "late ran in this boot: a second run is refused"));
    }
    if s.late.tried {
        return Err(stop("das Energiesparen wurde in diesem Start schon angefasst: erst neu starten", "late stopped half-way in this boot after it wrote registers"));
    }
    if !s.rings.eop_on || s.sdma.up.is_none() {
        return Err(stop("zuerst die Befehlsringe erproben", "late needs ringtest's end-of-pipe enables and both copy engines of this boot (Linux's late init follows every block's start)"));
    }
    Ok(())
}

/// The context CNTL registers of one hub, context 0 to 15 (`ctx_distance` 1, gfxhub_v12_0.c:492).
fn contexts(hub: &hub41::Hub) -> impl Iterator<Item = Reg> + '_ {
    (0..hub41::CONTEXTS).map(move |i| member(hub.context0_cntl, i, 1))
}

/// Every register the stage writes.
fn written() -> Vec<Reg> {
    let mut v = alloc::vec![sdma7::CNTL, c::SDMA1_CNTL, c::SELFRING_BASE_LOW, c::SELFRING_BASE_HIGH, c::SELFRING_CNTL, c::HDP_CLK_CNTL, c::HDP_MEM_POWER_CTRL, c::DAGB0_CNTL_MISC2, c::DAGB1_CNTL_MISC2, c::ATHUB_MISC_CNTL, gc12ring::CP_INT_CNTL_RING0, c::LSDMA_MEM_POWER_CTRL];
    v.extend(c::GC_CG.iter().copied().filter(|r| *r != c::RLC_CNTL));
    v.extend(contexts(&hub41::MM).chain(contexts(&hub41::GC)));
    v
}

pub fn allow(n: &NbRegs) -> Allow {
    Allow { stage: Stage::Late.name(), regs: written().into_iter().filter_map(|r| n.byte(r)).collect(), mem: Vec::new() }
}

pub fn run(s: &mut Session, c_: &Ctx, io: &mut Io, out: &mut Vec<String>) -> Result<(), Stop> {
    order(s)?;
    let bar2 = c_.facts.bar2.ok_or_else(|| stop("die Karte nennt ihren Türklingelbereich nicht", "no doorbell BAR (BAR2) in the card's PCI facts"))?;
    s.late.tried = true;
    s.late.doorbells = Some((bar2.phys, bar2.bytes));
    // The fence driver's trap enables of both copy engines (amdgpu_fence.c:608-635 over sdma_v7_0.c:1528-1544).
    for r in [sdma7::CNTL, c::SDMA1_CNTL] {
        io.modify(r, c::sdma_trap_on)?;
    }
    io.write(c::SELFRING_BASE_LOW, bar2.phys as u32)?;
    io.write(c::SELFRING_BASE_HIGH, (bar2.phys >> 32) as u32)?;
    io.write(c::SELFRING_CNTL, c::SELFRING_ON)?;
    for r in contexts(&hub41::MM).chain(contexts(&hub41::GC)) {
        io.modify(r, |v| v | hub41::f::CONTEXT_FAULT_INTERRUPTS)?;
    }
    out.push(format!("late: copy engines' traps, the self-ring aperture at {:#x}, the fault interrupts of 32 contexts on", bar2.phys));
    hdp(io)?;
    // mmhub_v4_1_0_update_medium_grain_clock_gating (mmhub_v4_1_0.c:542-576): both read, then each written if changed.
    let dagb = [io.read(c::DAGB0_CNTL_MISC2)?, io.read(c::DAGB1_CNTL_MISC2)?];
    for (r, v) in [c::DAGB0_CNTL_MISC2, c::DAGB1_CNTL_MISC2].into_iter().zip(dagb) {
        if c::dagb_gated(v) != v {
            io.write(r, c::dagb_gated(v))?;
        }
    }
    io.update(c::ATHUB_MISC_CNTL, c::athub_mgcg)?;
    io.update(c::ATHUB_MISC_CNTL, c::athub_ls)?;
    let ovr = gfx(s, io)?;
    s.late.override_now = Some(ovr);
    let v = io.read(c::LSDMA_MEM_POWER_CTRL)?;
    io.write(c::LSDMA_MEM_POWER_CTRL, c::lsdma_off(v))?;
    io.write(c::LSDMA_MEM_POWER_CTRL, c::lsdma_on(v))?;
    // gfx_v12_0_set_powergating_state(GATE): the boot's GFXOFF request dropped; the Allow is `livepm`'s.
    let now = io.card.hw().now_us();
    s.late.gfxoff().gate(now);
    s.late.passed = true;
    out.push(format!("late: clock gating on (RLC_CGTT_MGCG_OVERRIDE {ovr:#x}, HDP_SD, MMHUB and ATHUB), LSDMA's memory power gating on; GFXOFF may be allowed from here"));
    Ok(())
}

/// `hdp_v7_0_update_clock_gating(adev, true)` with HDP_SD.
fn hdp(io: &mut Io) -> Result<(), Stop> {
    let clk = io.read(c::HDP_CLK_CNTL)?;
    let mem = io.read(c::HDP_MEM_POWER_CTRL)?;
    io.write(c::HDP_CLK_CNTL, clk | c::HDP_RC_MEM_CLK_SOFT_OVERRIDE)?;
    io.write(c::HDP_MEM_POWER_CTRL, c::hdp_mem_off(mem))?;
    io.write(c::HDP_MEM_POWER_CTRL, c::hdp_mem_sd(mem))?;
    io.write(c::HDP_CLK_CNTL, clk & !c::HDP_RC_MEM_CLK_SOFT_OVERRIDE)
}

/// `gfx_v12_0_update_gfx_clock_gating(adev, true)`: what RLC_CGTT_MGCG_OVERRIDE holds after it.
fn gfx(s: &mut Session, io: &mut Io) -> Result<u32, Stop> {
    // Linux skips only the safe mode then and gates unprotected; BitsOS's own rule: no gating without the RLC, on a
    // card Linux never ran that way (row `late-gating`).
    if io.read(c::RLC_CNTL)? & c::RLC_ENABLE_F32 == 0 {
        return Err(stop("der Grafikteil läuft nicht", "RLC_CNTL.RLC_ENABLE_F32 is 0: BitsOS gates nothing without the RLC (Linux would skip the safe mode and gate unprotected)"));
    }
    io.write(c::RLC_SAFE_MODE, c::SAFE_MODE_ENTER)?;
    let r = gfx_safe(s, io);
    if r.is_err() {
        // A stop inside the safe mode leaves it, as Linux's exit does (`amdgpu_gfx_rlc_exit_safe_mode`): the RLC
        // held in it would keep the block awake and its gating half set for the rest of the boot.
        if io.read(c::RLC_CNTL).is_ok_and(|v| v & c::RLC_ENABLE_F32 != 0) {
            let left = io.write(c::RLC_SAFE_MODE, c::SAFE_MODE_CMD);
            klog::event!(Warn, "gx", "rdna4.late.safe_mode_left", left = left.is_ok(); "the late stage stopped inside the RLC's safe mode and wrote its exit");
        }
        return r;
    }
    if io.read(c::RLC_CNTL)? & c::RLC_ENABLE_F32 != 0 {
        io.write(c::RLC_SAFE_MODE, c::SAFE_MODE_CMD)?;
    }
    r
}

/// The steps inside the RLC's safe mode.
fn gfx_safe(s: &mut Session, io: &mut Io) -> Result<u32, Stop> {
    let b = io.byte(c::RLC_SAFE_MODE)?;
    if let Err(e) = psp::wait_reads(io.card.hw(), b, Cond::Masked { mask: c::SAFE_MODE_CMD, value: 0 }, psp::LINUX_POLLS, "RLC_SAFE_MODE") {
        match e {
            psp::PspError::Timeout { .. } => {
                s.late.safe_mode_late = true;
                klog::event!(Warn, "gx", "rdna4.late.safe_mode", reads = psp::LINUX_POLLS; "the RLC kept its safe mode's CMD bit; the gating goes on as Linux's does");
            }
            other => return Err(super::stage::psp_stop(other)),
        }
    }
    let mut ovr = io.update(c::RLC_CGTT_MGCG_OVERRIDE, c::coarse_override)?;
    io.update(c::RLC_CGCG_CGLS_CTRL, c::cgcg_ctrl)?;
    io.update(c::RLC_CGCG_CGLS_CTRL_3D, c::cgcg_ctrl)?;
    io.update(c::CP_RB_WPTR_POLL_CNTL, |_| c::POLL_CNTL)?;
    io.modify(c::CP_INT_CNTL, c::gui_idle)?;
    io.modify(c::SDMA0_RLC_CGCG_CTRL, c::sdma_cgcg)?;
    io.modify(c::SDMA1_RLC_CGCG_CTRL, c::sdma_cgcg)?;
    for step in c::OVERRIDE_STEPS {
        ovr = io.update(c::RLC_CGTT_MGCG_OVERRIDE, step)?;
    }
    io.modify(gc12ring::CP_INT_CNTL_RING0, c::gui_idle)?;
    Ok(ovr)
}

//! Wave 58: what the idle path (DI, `cardidle`) needs from the step `dal` (DS, row `dal-static`): what the PMFW
//! answered on DC's mailbox to GetSmuVersion (DALSMC 0x02) and GetNumUmcChannels (0x1C,
//! `dcn401_smu_get_num_of_umc_channels`, dcn401_clk_mgr_smu_msg.c:414; the trace's answer 16, load line 2298), which
//! sets the MALL's size (`dcn401_update_bw_bounding_box_fpu`, dcn401_resource.c:1779-1789), and that the step put
//! the trace's watermarks into the hub and allowed the memory's p-state switching before it.
//!
//! Linux's `dc_allow_idle_optimizations_internal` (dc.c:6646) sends no CAB command while the clock manager says the
//! SMU is absent: `dcn401_is_smu_present` (dcn401_clk_mgr.c:1524, :1612) is `smu_present`, which `dcn401_init_clocks`
//! sets only when GetSmuVersion answered on that mailbox (:231-236). On this card every CAB of Linux's came after the
//! commit's watermark burst and SetUclkPstateAllow 1 (trace load 26506-26558 before 28940), on pipes DC itself had
//! set up; the trace holds no CAB without them. So the idle path starts only where the step `dal` replayed that
//! commit: the mode the trace's, the hub on the trace's watermarks, the p-state switching allowed (the wave's brief,
//! stop instead of guess, Georg 25.11.; row `idle-pstate`). On the firmware's mode none of that is so, and the
//! reason is one plain line.
//!
//! The answers stay where the step keeps them (`Session::dal`); this reads them there, nothing holds a copy.

use super::dalstate::{Pstate, State, WmSet};
use super::smu14::RESP_OK;
use alloc::format;
use alloc::string::String;
use rdna4_core::dalsmc::msg;

/// DC's mailbox answers the idle path stands on (both the step `dal`'s, from the PMFW).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told {
    /// GetSmuVersion's answer: Linux's `smu_present`.
    pub smu_version: u32,
    /// GetNumUmcChannels' answer.
    pub umc_channels: u32,
}

/// Why the step `dal`'s state does not let the idle path start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unarmed {
    NotRun,
    Stopped,
    /// No OK with a value to this message.
    NoAnswer(u16),
    /// The firmware's mode, the PMFW's tables or Linux's commit are not ones the step can replay.
    Mode,
    Watermarks(WmSet),
    Pstate(Pstate),
}

impl Unarmed {
    pub fn words(self) -> String {
        const NOT_SENT: &str = "the display's power messages were not sent";
        match self {
            Unarmed::NotRun => format!("{NOT_SENT}: the step dal did not run in this boot"),
            Unarmed::Stopped => format!("{NOT_SENT}: the step dal stopped (its line says why)"),
            Unarmed::NoAnswer(m) => format!("{NOT_SENT}: the step dal got no OK with a value to message {m:#x} on DC's mailbox"),
            Unarmed::Mode => String::from(
                "the firmware's mode is not one the step dal could replay Linux's commit on (rdna4.dal.mode_unknown): no CAB on pipes the firmware set up, without the trace's watermarks and the memory's p-state switching (row idle-pstate)",
            ),
            Unarmed::Watermarks(w) => format!("the hub runs on {} watermarks, not the trace's: no CAB without them (row idle-pstate)", w.name()),
            Unarmed::Pstate(p) => format!("the memory's p-state switching is {}, not allowed: no CAB without it (row idle-pstate)", p.name()),
        }
    }
}

/// The two answers out of what the step told, once the step replayed Linux's commit in full.
pub fn of(dal: &State) -> Result<Told, Unarmed> {
    if !dal.ran {
        return Err(Unarmed::NotRun);
    }
    if dal.stop.is_some() {
        return Err(Unarmed::Stopped);
    }
    let answer = |m: u16| dal.sent.iter().find(|s| s.msg == m).filter(|s| s.answer == RESP_OK).and_then(|s| s.value).ok_or(Unarmed::NoAnswer(m));
    let told = Told { smu_version: answer(msg::GET_SMU_VERSION)?, umc_channels: answer(msg::GET_NUM_UMC_CHANNELS)? };
    if !dal.mode_equal() {
        return Err(Unarmed::Mode);
    }
    if dal.wm != WmSet::Trace {
        return Err(Unarmed::Watermarks(dal.wm));
    }
    if dal.pstate != Pstate::Allowed {
        return Err(Unarmed::Pstate(dal.pstate));
    }
    Ok(told)
}

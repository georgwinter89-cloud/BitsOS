//! Wave 58 (DS): what the step `dal` told the PMFW in this boot, kept in the card's session (`Session::dal`), the
//! one place that says it: the mode's verdict, the messages that went, the watermark set in force, the memory's
//! p-state switching as told. The idle event (`livepm`) and the idle path (`idleseam::of`: GetSmuVersion's and
//! GetNumUmcChannels' answers in `sent`) ask it here.

use super::dalmode::{self, Differ};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use dcn401_regs::dcn_4_1_0::f;

/// The memory's p-state switching as the step told the PMFW (SetUclkPstateAllow).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pstate {
    /// Not told: the PMFW does as its boot state says.
    #[default]
    NotTold,
    Disallowed,
    Allowed,
}

impl Pstate {
    pub const fn name(self) -> &'static str {
        match self {
            Pstate::NotTold => "not told",
            Pstate::Disallowed => "disallowed",
            Pstate::Allowed => "allowed",
        }
    }
}

/// Which watermarks the hub runs on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WmSet {
    /// What the firmware programmed: BitsOS wrote none.
    #[default]
    Firmware,
    /// Part of the trace's burst went in, then the step stopped.
    Partial,
    /// kwin's final mode's, the trace's burst (dal-mode.txt, part hub).
    Trace,
}

impl WmSet {
    pub const fn name(self) -> &'static str {
        match self {
            WmSet::Firmware => "the firmware's",
            WmSet::Partial => "partly the trace's (the step stopped in the burst)",
            WmSet::Trace => "the trace's (kwin's final mode)",
        }
    }
}

/// One message that crossed the display's mailbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sent {
    pub msg: u16,
    pub arg: u32,
    /// The answer register's code (`smu14::RESP_OK` for OK).
    pub answer: u32,
    /// The argument register's value read after an OK, where the message has one.
    pub value: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The step ran in this boot.
    pub ran: bool,
    /// The fields in which the firmware's mode differs from the trace's (empty: equal), once compared.
    pub mode: Option<Vec<Differ>>,
    /// The PMFW's clock tables differ from the trace's at this message (its answer, then the trace's).
    pub tables: Option<Differ>,
    /// Linux's commit told the DMUB its FAMS2 config, which the step cannot send (`dalseq::fams2`).
    pub fams2: Option<Differ>,
    pub sent: Vec<Sent>,
    pub hub_writes: u32,
    pub pstate: Pstate,
    pub wm: WmSet,
    /// Why the step stopped before its end, in plain words.
    pub stop: Option<String>,
    /// The comparison with the trace (`dalseq`).
    pub seq: String,
    /// DCHUBBUB_ARB_DRAM_STATE_CNTL as the step found it (None: not read), for its self-refresh force (row
    /// `dal-self-refresh`: the VBIOS forces self-refresh off, Linux's init allows it at a point BitsOS never has).
    pub dram_state: Option<u32>,
}

impl State {
    pub const fn new() -> State {
        State { ran: false, mode: None, tables: None, fams2: None, sent: Vec::new(), hub_writes: 0, pstate: Pstate::NotTold, wm: WmSet::Firmware, stop: None, seq: String::new(), dram_state: None }
    }

    /// The mode and the PMFW's tables are the trace's, and Linux's commit is one the step can replay: the
    /// mode-bound messages may go.
    pub fn mode_equal(&self) -> bool {
        self.mode.as_ref().is_some_and(Vec::is_empty) && self.tables.is_none() && self.fams2.is_none()
    }

    /// Every field that differs, the PMFW's table and the DMUB's part among them.
    pub fn differs(&self) -> Vec<Differ> {
        self.mode.iter().flatten().cloned().chain(self.tables.clone()).chain(self.fams2.clone()).collect()
    }

    /// The hub's self-refresh force as found: "forced off", "forced on" or "the hub's own", with the value.
    pub fn self_refresh(&self) -> String {
        let Some(v) = self.dram_state else { return String::from("not read") };
        let (value, enable) = (f::DCHUBBUB_ARB_DRAM_STATE_CNTL__DCHUBBUB_ARB_ALLOW_SELF_REFRESH_FORCE_VALUE, f::DCHUBBUB_ARB_DRAM_STATE_CNTL__DCHUBBUB_ARB_ALLOW_SELF_REFRESH_FORCE_ENABLE);
        let what = match (enable.get(v), value.get(v)) {
            (0, _) => "the hub's own",
            (_, 0) => "forced off",
            _ => "forced on",
        };
        format!("{what} ({v:#010x})")
    }

    pub fn describe(&self) -> String {
        if !self.ran {
            return String::from("display's word to the power controller: not run");
        }
        format!(
            "display's word to the power controller: mode {}, {} messages, {} hub writes, watermarks {}, uclk p-state {}{}",
            if self.mode_equal() { String::from("the trace's") } else { format!("not the trace's ({})", dalmode::words(&self.differs())) },
            self.sent.len(),
            self.hub_writes,
            self.wm.name(),
            self.pstate.name(),
            self.stop.as_ref().map_or(String::new(), |s| format!("; stopped: {s}"))
        )
    }
}

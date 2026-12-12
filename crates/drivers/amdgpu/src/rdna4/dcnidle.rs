//! Wave 58 (DI, spec row `dcn-idle`): DC's idle optimisation at a static desktop on the RX 9070 XT as Linux 7.3.1
//! runs it on this card. What the trace (trace-load, 97.27-97.49 s) and the source show, in order:
//!
//! 1. at the commit that lights the plane (here: once, at the attach): each lit HUBP's MALL configuration
//!    (`dcn32_update_mall_sel` dcn32_hwseq.c:675-718 through `program_mall_pipe_config`, load lines 26204-26211:
//!    USE_MALL_SEL 2 when the CAB fits), then the stream mask to the DMUB (`dc_dmub_srv_notify_stream_mask`, GPINT
//!    IDLE_OPT_NOTIFY_STREAM_MASK, load line 26217), one bit per pipe with a stream;
//! 2. the idle state manager (`dcnism`, amdgpu_dm_ism.c) on every flip: EXIT before a commit touches the display,
//!    ENTER once the flip landed and none is pending; after the hysteresis `dc_allow_idle_optimizations(true)`;
//! 3. `dc_allow_idle_optimizations` (dc/core/dc.c:6646-6680): nothing when the state is already the one asked for,
//!    else `dcn401_apply_idle_power_optimizations` (dcn401_hwseq.c:1260-1334), one DMUB command CAB_FOR_SS with
//!    Linux's WAIT: FIT_IN_CAB with the ways the picture takes (`plan`), NO_IDLE_OPTIMIZATION to leave.
//!
//! Not on this card, so not here: IPS (no `caps.ips_support` in dcn401_resource.c, no IDLE_OPT command), the OTG's
//! static screen control (Linux writes it at a stream's enable and with DRR only, dcn401_hwseq.c:829 and
//! dcn10_hwseq.c:3469; the firmware's mode has no DRR), FAMS2 and DRR (they need a VRR mode and DML2's bandwidth
//! output: row `flip-lock`). Linux's CAB on a timeout logs and goes on; here any fault stops the idle path for the
//! boot with one plain line (`rdna4.dmub.idle_stopped`) and the desktop goes on as without it. A fault after the
//! write pointer went out leaves the CAB's state unknown (the DMUB may still take the command): the next exit, the
//! hang and the Reload send the disallow once more (`Core::settle`).

use super::dcnism::{Commit, Config, Event, Ism, State};
use super::dmubinbox::{self, Fault, InboxIo, Ring};
use super::idleio::{Bus, HUBPS};
use super::idleseam::{Told, Unarmed};
use super::runhw::RegIo;
use super::vramio::Vram;
use alloc::format;
use alloc::string::String;
use core::ops::Deref;
use rdna4_core::devinfo::external_rev;
use rdna4_core::dmubcmd::{self, RB_CMD_SIZE};

/// What the attach knows, each from its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inputs {
    /// The stage `dmub`: passed, fused off, said ready (`dmubstage::State`).
    pub dmub_passed: bool,
    pub dmub_unsupported: bool,
    pub dmub_ready: bool,
    /// DC's mailbox answers as the step `dal` got them once it replayed Linux's commit (`idleseam::of`), else why
    /// not.
    pub told: Result<Told, Unarmed>,
    /// The card's revision (the NBIO strap's `rev_id`, the attach's): Linux's `hw_internal_rev` is
    /// `devinfo::external_rev` of it.
    pub rev_id: Option<u32>,
    /// The picture the lit HUBPs scan (linear ARGB8888, `dcnscan::plan` holds it), its width and height in pixels.
    pub width: u32,
    pub height: u32,
    /// The lit HUBPs (bit n: HUBP n), the stream mask.
    pub lit: u16,
    /// One frame of the firmware's mode in ns (`scanout::Timing::period_ns`).
    pub frame_ns: u64,
}

/// What the idle path will send, derived before anything is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// DC's mailbox's GetSmuVersion answer the plan stands on (`idleseam::Told`).
    pub smu_version: u32,
    pub lit: u16,
    pub mall_bytes: u32,
    pub max_cab: u32,
    pub ways: u32,
    /// USE_MALL_SEL (`dmubcmd::mall_sel`): static screen from the MALL when the CAB fits, else none.
    pub mall_sel: u32,
    pub allow: [u8; RB_CMD_SIZE],
    pub frame_ns: u64,
}

impl Plan {
    /// The picture fits in the CAB (`dmubcmd::fits`, the one test behind `mall_sel` and `allow`).
    pub fn fits(&self) -> bool {
        dmubcmd::fits(self.ways)
    }
}

/// The picture of the trace's mode (kwin's 2560 x 1440, section 6 "What Linux does here"): the only one whose CAB
/// size was held against Linux's run (row `idle-ways`); another is a mode the trace does not hold.
pub const TRACE_PICTURE: (u32, u32) = (2560, 1440);
/// The scanned plane's bytes a pixel: linear ARGB8888, as `dcnscan::plan` holds it.
const BYTES_PER_PIXEL: u32 = 4;

/// Stop instead of guess: every input must be there, or nothing is sent and the reason is one plain line.
pub fn plan(i: &Inputs) -> Result<Plan, String> {
    if !i.dmub_passed {
        return Err(String::from("the DMUB was not started in this boot (stage dmub)"));
    }
    if i.dmub_unsupported {
        return Err(String::from("the DMUB is fused off (DC_DMCUB_ENABLE 0): Linux runs no CAB without it"));
    }
    if !i.dmub_ready {
        return Err(String::from("the DMUB never said ready: it takes no command"));
    }
    let told = i.told.map_err(Unarmed::words)?;
    // Linux keeps the VBIOS's channel count then (dcn401_resource.c:1785), which BitsOS does not read.
    if told.umc_channels == 0 {
        return Err(String::from("the PMFW gave no channel count (GetNumUmcChannels 0): Linux would take the VBIOS's, which BitsOS does not read"));
    }
    if (i.width, i.height) != TRACE_PICTURE {
        return Err(format!("the picture is {} x {}, not the trace's {} x {}: its CAB size was never held against Linux's", i.width, i.height, TRACE_PICTURE.0, TRACE_PICTURE.1));
    }
    if i.lit == 0 || i.lit >> HUBPS != 0 {
        return Err(format!("no lit pipe to name to the DMUB (mask {:#x})", i.lit));
    }
    if i.frame_ns == 0 {
        return Err(String::from("the mode's frame length is not known: no hysteresis"));
    }
    let rev = i.rev_id.ok_or("the card's revision (STRAP0) was not read at the attach: the MALL's clamp is not known")?;
    let mall_bytes = dmubcmd::linear_mall_bytes(i.width, i.height, BYTES_PER_PIXEL).ok_or("the picture's size in the MALL overflows")?;
    let max_cab = dmubcmd::max_cab_bytes(told.umc_channels, external_rev(rev));
    let ways = dmubcmd::mall_ways(mall_bytes, max_cab);
    Ok(Plan { smu_version: told.smu_version, lit: i.lit, mall_bytes, max_cab, ways, mall_sel: dmubcmd::mall_sel(ways), allow: dmubcmd::allow_for(ways), frame_ns: i.frame_ns })
}

/// Counters for the journal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub allows: u64,
    pub disallows: u64,
    /// OPTIMIZED_IDLE entered.
    pub idles: u64,
    /// The longest wait for the DMUB in reads of DMCUB_INBOX1_RPTR.
    pub reads_max: u32,
    /// Presents that wrote the shown buffer without leaving idle (the lock stayed busy, `Idle::busy_try`).
    pub unguarded: u64,
}

/// `dc->idle_optimizations_allowed` as BitsOS knows it: Linux's bool, and what a fault leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cab {
    Off,
    On,
    /// A command went out and its answer was not Linux's: the DMUB may still take it.
    Unknown,
    /// Unknown, and the disallow sent once more was not taken either.
    Lost,
}

impl Cab {
    pub fn name(self) -> &'static str {
        match self {
            Cab::Off => "off",
            Cab::On => "on",
            Cab::Unknown => "unknown",
            Cab::Lost => "lost",
        }
    }
}

/// The idle path's state under its one lock (Linux's `dc_lock` around the ISM and the DMUB's lock around a command).
pub struct Core {
    pub ism: Ism,
    pub ring: Ring,
    pub cab: Cab,
    pub plan: Plan,
    pub stopped: Option<String>,
    pub counts: Counts,
    /// What is to be said once the lock is given back (`Notes::say`): a log line can reach the console, whose
    /// present into the shown buffer tries this very lock.
    notes: Notes,
}

/// The journal's lines of a locked section, said after it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notes {
    /// The first allow: (ways, bytes in the MALL, reads of the wait).
    pub on: Option<(u32, u32, u32)>,
    pub stopped: Option<String>,
    /// The disallow sent once more after a stop was not taken: why.
    pub lost: Option<String>,
}

impl Notes {
    pub fn say(self) {
        if let Some((ways, bytes, reads)) = self.on {
            klog::event!(Info, "gx", "rdna4.dcn.idle_on", ways = ways, mall_bytes = bytes, reads = reads;
                "the desktop stood still: the DMUB keeps the picture in the MALL (CAB) as Linux does");
        }
        if let Some(why) = self.stopped {
            say_stopped(&why);
        }
        if let Some(why) = self.lost {
            klog::event!(Error, "gx", "rdna4.dmub.cab_lost", why = why.as_str();
                "the DMUB took neither the command nor the disallow after it: the picture may stand still until a restart");
        }
    }
}

/// `rdna4.dmub.idle_stopped`: the one plain line of a stop.
pub fn say_stopped(why: &str) {
    klog::event!(Warn, "gx", "rdna4.dmub.idle_stopped", why = why; "the display's idle optimisation is off for this boot; the desktop runs as before");
}

impl Core {
    pub fn new(plan: Plan) -> Core {
        Core { ism: Ism::new(Config::LINUX, plan.frame_ns), ring: Ring::new(), cab: Cab::Off, plan, stopped: None, counts: Counts::default(), notes: Notes::default() }
    }

    /// The path ends for the boot; its line is said once the lock is given back.
    pub fn stop(&mut self, why: String) {
        if self.stopped.is_none() {
            self.notes.stopped = Some(why.clone());
            self.stopped = Some(why);
        }
    }

    /// The lines to say, taken (the caller says them after the lock).
    pub fn notes(&mut self) -> Notes {
        core::mem::take(&mut self.notes)
    }

    /// `dc_allow_idle_optimizations_internal`: only a change sends, and only Linux's command.
    fn allow(&mut self, io: &mut dyn InboxIo, allow: bool) {
        let want = if allow { Cab::On } else { Cab::Off };
        if self.stopped.is_some() || want == self.cab {
            return;
        }
        let e = if allow { self.plan.allow } else { off() };
        match self.ring.run(io, &e) {
            Ok(reads) => {
                self.cab = want;
                self.counts.reads_max = self.counts.reads_max.max(reads);
                if allow {
                    self.counts.allows += 1;
                    if self.counts.allows == 1 {
                        self.notes.on = Some((self.plan.ways, self.plan.mall_bytes, reads));
                    }
                } else {
                    self.counts.disallows += 1;
                }
            }
            Err(f) => {
                // Taken or not, the entry stands between the two pointers: the DMUB may still run it.
                let open = !self.ring.settled();
                if open {
                    self.cab = Cab::Unknown;
                }
                let what = if allow { "allow" } else { "disallow" };
                self.stop(format!("CAB_FOR_SS {what}: {}{}", f.text(), if open { "; the CAB's state is not known" } else { "" }));
            }
        }
    }

    /// After a stop: the disallow once more while the CAB may be on (`again`: also after that already failed, for
    /// the hang and the Reload). Lost when it is not taken either.
    pub fn settle(&mut self, io: &mut dyn InboxIo, again: bool) {
        let tries = match self.cab {
            Cab::On | Cab::Unknown => true,
            Cab::Lost => again,
            Cab::Off => false,
        };
        if !tries {
            return;
        }
        match self.ring.run(io, &off()) {
            Ok(reads) => {
                self.cab = Cab::Off;
                self.counts.disallows += 1;
                self.counts.reads_max = self.counts.reads_max.max(reads);
            }
            Err(f) => {
                if self.cab != Cab::Lost {
                    self.notes.lost = Some(format!("CAB_FOR_SS disallow after the stop: {}", f.text()));
                }
                self.cab = Cab::Lost;
            }
        }
    }

    fn commit(&mut self, io: &mut dyn InboxIo, c: Commit) {
        if c.disallows() {
            self.allow(io, false);
        }
        if c.allows() {
            self.allow(io, true);
        }
    }

    /// One event of the ISM at `now`, its commits sent.
    pub fn event(&mut self, io: &mut dyn InboxIo, e: Event, now: u64) {
        if self.stopped.is_some() {
            return;
        }
        let before = self.ism.state;
        for c in self.ism.event(e, now).into_iter().flatten() {
            self.commit(io, c);
        }
        if self.ism.state == State::OptimizedIdle && before != State::OptimizedIdle {
            self.counts.idles += 1;
        }
    }

    /// The idle thread's look at `now`: ENTER when nothing touches the display (`free`) and the last flip landed
    /// (`settled`), then every deadline that passed. The next deadline.
    pub fn tick(&mut self, io: &mut dyn InboxIo, now: u64, free: bool, settled: bool) -> Option<u64> {
        if self.ism.state == State::FullPowerRunning && free && settled {
            self.event(io, Event::EnterIdleRequested, now);
        }
        while let Some(e) = self.ism.due(now) {
            if self.stopped.is_some() {
                break;
            }
            self.event(io, e, now);
        }
        self.ism.deadline()
    }
}

/// The attach's sends, before the first idle (Linux's commit order, load lines 26204-26217): each lit HUBP's MALL
/// configuration, then the stream mask. A fault is the stop's reason.
pub fn arm<R: Deref<Target: RegIo>, V: Deref<Target: Vram>>(bus: &mut Bus<R, V>, p: &Plan) -> Result<u32, String> {
    for h in (0..HUBPS).filter(|h| p.lit & 1 << h != 0) {
        if !bus.update_mall_sel(h, p.mall_sel, false) {
            // Half written or not, harmless: the HUBP fetches from the MALL only while the CAB is on, never now.
            return Err(format!("HUBP{h}'s DCHUBP_MALL_CONFIG could not be set as Linux sets it"));
        }
    }
    dmubinbox::stream_mask(bus, p.lit).map_err(|f: Fault| format!("the stream mask: {}", f.text()))
}

/// `NO_IDLE_OPTIMIZATION`: `dc_allow_idle_optimizations(false)`'s command.
pub fn off() -> [u8; RB_CMD_SIZE] {
    dmubcmd::cab(dmubcmd::Cab::NoIdleOptimization, 0)
}

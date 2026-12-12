//! Wave 50 (PM): the card's power management at run time, on the card that shows the picture:
//!
//! - the thread `amdgpu-rdna4-pm`, started as the boot's last step (`cardup`): it sends AllowGfxOff once Linux's
//!   delay passed with no hold (`gfxoff::GfxOff::due`, Linux's `gfx_off_delay_work`), and every `SAMPLE_NS` reads
//!   the SMU's metrics table as `smu_v14_0_2_get_gpu_metrics` does (`liveih::metrics`, the thermal taker's gated
//!   transfer) into the journal's metric series (`klog::gauge!`s, `put`); 30 s after the desktop came up it
//!   writes one event with power, clocks, temperatures, GFXOFF and the gating (`rdna4.pm.idle`, `idle_text`), and
//!   since wave 58 DC's idle optimisation (`cardidle::report`: the CAB allowed, its ways, the counts, the ISM's state),
//!   so the desk reads the card's idle power from the Lexar after a round;
//! - the Reload hook that sends DisallowGfxOff first (`PmQuiesce`), registered before the stage `late` and so
//!   after every hook that touches GC: hooks run newest first;
//! - the holds of the stage calls and of INFO's register reads (`hold_for`).
//!
//! A lost card (Georg's hang rule) is asked nothing: no Allow, no metrics; the series stop.

use super::gfxoff::{Due, GfxOff};
use super::latestage::State;
use super::liveih::LiveCard;
use super::regs14::Regs14;
use crate::devs::Device;
use crate::gpucore::psp::Hw;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use hal::mmio::IoMem;
use rdna4_core::metrics14::{self, Metrics};

/// How often the metrics go into the series: klogd's sampler's own period (2 s).
pub const SAMPLE_NS: u64 = 2_000_000_000;
/// When the one idle event goes out after the desktop came up.
pub const IDLE_AFTER_NS: u64 = 30_000_000_000;
/// The session's bound for a holder outside it (`liveih::thermal_look`'s).
const LOCK_NS: u64 = 3_000_000_000;

klog::gauge!(POWER, "gpu.rdna4.power", Milliwatt);
klog::gauge!(BOARD_POWER, "gpu.rdna4.board_power", Milliwatt);
klog::gauge!(GFXCLK, "gpu.rdna4.gfxclk", KHz);
klog::gauge!(MEMCLK, "gpu.rdna4.memclk", KHz);
klog::gauge!(SOCCLK, "gpu.rdna4.socclk", KHz);
klog::gauge!(FCLK, "gpu.rdna4.fclk", KHz);
klog::gauge!(GFX_BUSY, "gpu.rdna4.gfx_busy", Pct);
klog::gauge!(MEM_BUSY, "gpu.rdna4.mem_busy", Pct);
klog::gauge!(EDGE, "gpu.rdna4.temp.edge", Millicelsius);
klog::gauge!(HOTSPOT, "gpu.rdna4.temp.hotspot", Millicelsius);
klog::gauge!(MEM_TEMP, "gpu.rdna4.temp.mem", Millicelsius);
klog::gauge!(FAN, "gpu.rdna4.fan_rpm", Count);
klog::gauge!(THROTTLE, "gpu.rdna4.throttle", Count);
klog::gauge!(GFXOFF_ALLOWED, "gpu.rdna4.gfxoff", Count);
klog::counter!(METRICS_FAILED, "gpu.rdna4.metrics_failed");

const ALL: [&klog::metrics::Gauge; 14] = [&POWER, &BOARD_POWER, &GFXCLK, &MEMCLK, &SOCCLK, &FCLK, &GFX_BUSY, &MEM_BUSY, &EDGE, &HOTSPOT, &MEM_TEMP, &FAN, &THROTTLE, &GFXOFF_ALLOWED];

/// One metrics read into the series, in the gauges' units (W, MHz, % and degrees of the table times 1000, % times
/// 100); the clocks as gpu_metrics reports them (`Metrics::gfxclk`, `memclk`).
pub fn put(m: &Metrics, gfxoff_allowed: bool) {
    POWER.set(u64::from(m.socket_power) * 1000);
    BOARD_POWER.set(u64::from(m.board_power) * 1000);
    GFXCLK.set(u64::from(m.gfxclk()) * 1000);
    MEMCLK.set(u64::from(m.memclk()) * 1000);
    SOCCLK.set(u64::from(m.socclk_now) * 1000);
    FCLK.set(u64::from(m.fclk_now) * 1000);
    GFX_BUSY.set(u64::from(m.gfx_activity) * 100);
    MEM_BUSY.set(u64::from(m.uclk_activity) * 100);
    EDGE.set(u64::from(m.temps.edge) * 1000);
    HOTSPOT.set(u64::from(m.temps.hotspot) * 1000);
    MEM_TEMP.set(u64::from(m.temps.mem) * 1000);
    FAN.set(u64::from(m.fan_rpm));
    THROTTLE.set(u64::from(m.throttle));
    GFXOFF_ALLOWED.set(u64::from(gfxoff_allowed));
}

/// The series stop (a lost card, a read that failed): no stale value stands in the journal.
pub fn clear() {
    ALL.iter().for_each(|g| g.clear());
}

/// The throttlers whose bits are set, by Linux's names.
pub fn throttlers(bits: u32) -> String {
    let named: alloc::vec::Vec<&str> = metrics14::THROTTLER_NAMES.iter().enumerate().filter(|(i, _)| bits & 1 << i != 0).map(|(_, n)| *n).collect();
    if named.is_empty() { String::from("none") } else { named.join(",") }
}

/// The idle event's words: what the card's power controller says after the desktop stood for `IDLE_AFTER_NS`,
/// with GFXOFF's state, the gating the late stage left and the page faults (GFXHUB, MMHUB) since the boot: each
/// GFXHUB fault takes GFXOFF back (`gfxih`), so a fault with every picture keeps the block awake. Wave 58: what the
/// display told the PMFW (`dal`: the memory's p-state switching and the watermarks in force).
pub fn idle_text(m: &Metrics, g: &super::gfxoff::Report, late: Option<u32>, faults: [u64; 2], dal: &super::dalstate::State) -> String {
    format!(
        "power {} W (board {} W), gfx {} MHz at {} % busy (target {} MHz), memory {} MHz at {} % busy, soc {} MHz, fabric {} MHz, dcf {} MHz, video {} % busy; edge {} C, hotspot {} C, memory {} C; fan {} rpm ({} % pwm); throttling {}; pcie gen {} x{}; gfxoff {} (allow {}, disallow {}, failed {}, requests {}); clock gating {}; page faults since the boot: gfxhub {}, mmhub {}; uclk p-state {}, watermarks {}",
        m.socket_power,
        m.board_power,
        m.gfxclk(),
        m.gfx_activity,
        m.gfxclk_target,
        m.memclk(),
        m.uclk_activity,
        m.socclk_now,
        m.fclk_now,
        m.dcfclk_now,
        m.vcn_activity,
        m.temps.edge,
        m.temps.hotspot,
        m.temps.mem,
        m.fan_rpm,
        m.fan_pwm,
        throttlers(m.throttle),
        m.pcie_rate,
        m.pcie_width,
        g.state(),
        g.allows,
        g.disallows,
        g.failures,
        g.requests,
        late.map_or(String::from("not on (the late stage did not pass)"), |o| format!("on (RLC_CGTT_MGCG_OVERRIDE {o:#x})")),
        faults[0],
        faults[1],
        dal.pstate.name(),
        dal.wm.name(),
    )
}

fn regs(dev: &Device) -> Result<Regs14, String> {
    let card = super::live::card_now(dev).ok_or("the card is not attached")?;
    let att = card.state.as_ref().map_err(|_| "the attach stopped")?;
    Regs14::from(&att.discovery).ok_or_else(|| String::from("the table does not name the registers"))
}

/// Holds GFXOFF off while it lives (`release` on drop, at the kernel's clock).
pub struct Hold(Option<Arc<GfxOff>>);

impl Drop for Hold {
    fn drop(&mut self) {
        if let Some(g) = self.0.take() {
            g.release(time::now_ns() / 1000);
        }
    }
}

/// A hold under the session's lock `s` (a stage call): Err when the Disallow failed, and then nothing of GC may be
/// read; the hold is given back at once.
pub fn hold_in(s: &mut super::session::Session, dev: &Device) -> Result<Hold, String> {
    let Some(g) = s.late.gfxoff_if_made().cloned() else { return Ok(Hold(None)) };
    let o = super::owner::get(dev.key).ok_or("the card has no kept mappings in this boot")?;
    let awake = g.hold_locked(&mut LiveCard(o), &regs(dev)?);
    let hold = Hold(Some(g));
    if !awake {
        return Err(String::from("GFXOFF could not be taken back (DisallowGfxOff failed): the graphics block's registers stay unread"));
    }
    Ok(hold)
}

/// A hold from outside the session (INFO's register reads): the session's lock for the Disallow, bounded.
pub fn hold_for(dev: &Device) -> Result<Hold, String> {
    let mut s = dev.stages.0.lock_timeout(LOCK_NS).ok_or("the card's session stayed busy for 3 s")?;
    hold_in(&mut s, dev)
}

/// A Reload: DisallowGfxOff when it was allowed, before the hooks that halt GC (registered after them).
struct PmQuiesce {
    bar5: &'static IoMem,
    regs: Regs14,
    gfx: Arc<GfxOff>,
}

/// BAR5 with busy waits and no lock, as the other hooks reach the card (`liveih::QuiesceIo`'s rule).
struct Raw(&'static IoMem);

impl Hw for Raw {
    fn reg_read(&mut self, byte: u32) -> Option<u32> {
        self.0.read32(byte as usize).ok()
    }
    fn reg_write(&mut self, byte: u32, value: u32) -> bool {
        self.0.write32(byte as usize, value).is_ok()
    }
    fn mem_read(&mut self, _at: u64, _buf: &mut [u8]) -> bool {
        false
    }
    fn mem_write(&mut self, _at: u64, _data: &[u8]) -> bool {
        false
    }
    fn now_us(&mut self) -> u64 {
        time::now_ns() / 1000
    }
    fn delay_us(&mut self, us: u64) {
        time::delay_us(us)
    }
}

impl devmodel::Quiesce for PmQuiesce {
    fn name(&self) -> &str {
        "amdgpu.rdna4.gfxoff"
    }
    fn quiesce(&self) {
        self.gfx.quiesce(&mut Raw(self.bar5), &self.regs);
    }
}

/// Before the stage `late`: the Reload hook, once per boot (the late stage runs once).
pub fn arm_quiesce(dev: &'static Device, st: &mut State) -> Result<(), String> {
    if st.hooked {
        return Ok(());
    }
    let o = super::owner::of(dev)?;
    let gfx = st.gfxoff();
    devmodel::register_quiesce(Arc::new(PmQuiesce { bar5: o.bar5(), regs: regs(dev)?, gfx }));
    st.hooked = true;
    Ok(())
}

/// The boot's last step: the thread, once.
pub fn start(dev: &'static Device) -> Result<String, String> {
    let gfx = dev.stages.0.lock().late.gfxoff_if_made().cloned().ok_or("the late stage did not run: no GFXOFF, no power management")?;
    let regs = regs(dev)?;
    let o = super::owner::get(dev.key).ok_or("the card has no kept mappings in this boot")?;
    let up = time::now_ns();
    sched::spawn("amdgpu-rdna4-pm", sched::Class::Normal, move || run(dev, o, &gfx, &regs, up)).map_err(|e| format!("the power management's thread: {e:?}"))?;
    Ok(String::from("power management runs: GFXOFF 100 ms after the last hold, the SMU's metrics every 2 s into the journal, the idle event 30 s from now"))
}

fn run(dev: &'static Device, o: &'static super::owner::Owner, gfx: &GfxOff, regs: &Regs14, up: u64) {
    let (mut next_sample, mut said) = (up, false);
    loop {
        if o.hang.is_lost() {
            clear();
            klog::event!(Info, "gx", "rdna4.pm.stopped"; "the card is lost: no GFXOFF and no metrics any more");
            return;
        }
        let now = time::now_ns();
        let mut wait = match gfx.due(now / 1000) {
            Due::Now => match dev.stages.0.lock_timeout(LOCK_NS) {
                Some(_s) => match gfx.allow_locked(&mut LiveCard(o), regs, time::now_ns() / 1000) {
                    Due::AfterUs(us) => us * 1000,
                    _ => SAMPLE_NS,
                },
                None => SAMPLE_NS,
            },
            Due::AfterUs(us) => us * 1000,
            Due::Idle => SAMPLE_NS,
        };
        if now >= next_sample {
            next_sample = now + SAMPLE_NS;
            sample(dev, gfx, o, &mut said, now.saturating_sub(up) >= IDLE_AFTER_NS);
        }
        wait = wait.min(next_sample.saturating_sub(now)).max(1_000_000);
        gfx.sleep(wait);
    }
}

fn sample(dev: &'static Device, gfx: &GfxOff, o: &super::owner::Owner, said: &mut bool, idle_due: bool) {
    let m = match super::liveih::metrics(dev) {
        Ok(m) => m,
        Err(why) => {
            METRICS_FAILED.inc();
            clear();
            if idle_due && !*said {
                *said = true;
                klog::event!(Warn, "gx", "rdna4.pm.idle", read = why.as_str(), gfxoff = gfx.describe().as_str(); "the card's idle power could not be read");
            }
            return;
        }
    };
    let r = gfx.report();
    put(&m, r.asleep);
    if idle_due && !*said && !o.hang.is_lost() {
        *said = true;
        // The session stayed busy: the event says so (`session_read`), the gating and faults then read as none.
        let looked = dev.stages.0.lock_timeout(LOCK_NS).map(|s| (s.late.passed.then_some(s.late.override_now).flatten(), s.nb.ih.as_ref().map_or([0, 0], |i| i.reader.faults.count), s.dal.clone()));
        let session_read = looked.is_some();
        let (late, faults, dal) = looked.unwrap_or((None, [0, 0], super::dalstate::State::new()));
        // Wave 58: DC's idle optimisation as the idle path left it (none while it runs a command or did not start),
        // read after the session's lock is given back: the two are never held at once.
        let dcn = super::cardidle::report();
        let dcn_text = dcn.as_ref().map_or_else(|| String::from("dcn idle: not running in this boot (see rdna4.dmub.idle_stopped)"), |d| d.text());
        klog::event!(
            Info, "gx", "rdna4.pm.idle",
            power_w = m.socket_power, board_w = m.board_power, gfxclk = m.gfxclk(), gfx_busy = m.gfx_activity, memclk = m.memclk(), mem_busy = m.uclk_activity,
            edge = m.temps.edge, hotspot = m.temps.hotspot, mem = m.temps.mem, fan_rpm = m.fan_rpm, throttle = klog::Hex(u64::from(m.throttle)),
            gfxoff_allowed = r.asleep, gfxoff_allows = r.allows, gfxoff_off = r.off, gating = late.is_some(), gfxhub_faults = faults[0], session_read = session_read,
            fclk = m.fclk_now, dcfclk = m.dcfclk_now, dal_pstate = dal.pstate.name(), dal_wm = dal.wm.name(), dal_mode_equal = dal.mode_equal(),
            dcn_idle_allowed = dcn.as_ref().is_some_and(|d| d.cab == super::dcnidle::Cab::On), dcn_cab = dcn.as_ref().map_or("none", |d| d.cab.name()),
            dcn_cab_ways = dcn.as_ref().map_or(0, |d| d.ways), dcn_allows = dcn.as_ref().map_or(0, |d| d.counts.allows), dcn_disallows = dcn.as_ref().map_or(0, |d| d.counts.disallows),
            dcn_unguarded = dcn.as_ref().map_or(0, |d| d.counts.unguarded), dcn_state = dcn.as_ref().map_or("none", |d| d.state), dcn = dcn_text.as_str(),
            what = idle_text(&m, &r, late, faults, &dal).as_str();
            "the RX 9070 XT 30 s after the desktop came up"
        );
    }
}

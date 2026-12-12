//! Wave 45, item RT: the RX 9070 XT's start at boot, modelled on the 780M's `hw::boot` (its bound, its stick wait,
//! its single flight); wired into the boot by wave 47 (BW: `hw::boot::start` starts it for the card whose firmware
//! picture is the console). It runs what the measurement run runs (`messung::RUN`: the 20 stages of `Stage::CHAIN`,
//! the DMUB's start among them since wave 46, then the copy engines' and the rings' rungs) through the one path every
//! caller takes (`livestage::run_one`, here behind `Chip::stage`), holding the card's stage calls for the whole run,
//! and stops at the first stage the measurement's stop rule stops at (`messung::next`). Then, still holding them and
//! only within the bound, the last step (`Chip::up`, `cardup`): the runtime, the hang's thread, the node and the
//! flip. It has no question, no protocol and no power-off.
//!
//! - **Before any write** (reads only): the stick with the firmware within the bound, the measurement's checks of
//!   the card, its driver path, its attach and the twelve firmware files (`messcheck::judge`), then the look
//!   `alive`: `C2PMSG_81` must read 0. Georg's Reload rule (DECISIONS 20.11.2026): after the card ran, it comes up
//!   again only after a full power-off. A secure OS that runs (`C2PMSG_81` not 0, Linux's
//!   `soc24_need_reset_on_init`, soc24.c:242-257, where Linux then resets the card, amdgpu_device.c:4036-4066), a
//!   value that does not read, or a note of the kernel before this Reload saying it sent to the bootloader, is
//!   refused with one plain line and nothing written.
//! - **A stop** writes nothing more: each stage's own end already ran inside it (`stage::run`); the card stays as
//!   the last stage that passed left it, its engines idle; the IH thread and the thermal taker stay on (no
//!   Reload hook runs at a stop: the IH's would switch the IH off and blind the taker). The Reload hooks stay
//!   armed for the Reload. Not Linux: Linux has no half start (section 7 row `boot-stop-state`). The DMUB's start
//!   (`dmub`) has no Reload hook: Linux's fini does not hold it in reset again, and the card comes up again only
//!   after a full power-off (row `dmub-reload`).
//! - **The IH reader** must run once `ih` passed: without it the thermal taker hears nothing, so the run stops.
//! - **The bound** (`hw::boot::BOUND_NS`, 30 s from the thread's start): no stage starts past it.
//! - **A hang** of the card later is its owner's flag (`hang`): the answer says the PC needs a restart, the
//!   console gets its line (`cardhang`).
//! - **The screen** (`hw::boot::Screen`): the desktop is held from the thread's start to its end, then told up (the
//!   node and the flip stand) or given the console's line (`console_line`).

use super::bootrec::{self, BETWEEN, BootRec, Protocol};
use super::depth;
use super::hang::Hang;
use super::ihhooks::Hooks;
use super::messcheck;
use super::messproto::{self as proto, first_read};
use super::messtherm::Watch;
use super::messung::{self, Card, Next, RUN};
use super::stage::Stage;
use crate::devs::Key;
use crate::gpucore::trail::Access;
use crate::hw::boot::{STICK_DIR, STICK_POLL_NS, Screen, in_time};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use ksync::Mutex;
use rdna4_core::bootnote::BootNote;

/// Where the card's start at boot ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// The stick did not mount within the bound: no firmware, nothing touched.
    NoStick,
    /// A `gx_bringup` or the measurement holds the card's stage calls: nothing touched.
    Busy,
    /// A check before any write said no (the card, its driver path, its attach, a firmware file).
    Refused,
    /// The card ran since it was switched on: it comes up only after a full power-off. Nothing written.
    Warm,
    /// The stop rule stopped at this stage.
    Stage(Stage),
    /// `ih` passed, but no thread reads the rings (the thermal taker would hear nothing).
    Reader,
    /// The thermal taker took an alert, or a temperature is near its limit, or it could not be read.
    Thermal,
    /// Past the bound before the next stage, before the runtime, before the node or before the flip.
    Late,
    /// The runtime could not be made from the chain's session (`cardrt::make`).
    Runtime,
    /// The hang's thread did not start.
    Watch,
    /// The job half, the backend, its proof or the node did not come up (`cardnode`).
    Node,
    /// The flip over the firmware's picture, or gopfb's flip engine (`cardflip`, `consoleslot`).
    Flip,
}

impl Fail {
    /// The word in the log and in the console's line.
    pub fn word(self) -> &'static str {
        match self {
            Fail::NoStick => "stick",
            Fail::Busy => "busy",
            Fail::Refused => "refused",
            Fail::Warm => "warm",
            Fail::Stage(s) => s.name(),
            Fail::Reader => "reader",
            Fail::Thermal => "thermal",
            Fail::Late => "late",
            Fail::Runtime => "runtime",
            Fail::Watch => "watch",
            Fail::Node => "node",
            Fail::Flip => "flip",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The chain and the rungs passed, the runtime, the node (this render minor) and the flip stand.
    Up(u32),
    Failed { fail: Fail, why: String },
}

/// What one start did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub outcome: Outcome,
    /// From the stick's wait to the chain's line; the outcome's own lines are `end_lines`.
    pub lines: Vec<String>,
    /// The last step's lines once the chain stood (`Chip::up`: runtime, job rungs, proof, node, flip), in its order.
    pub ups: Vec<String>,
    /// The stages asked, in order (a refused call counts: it was asked); the look `alive` is not one.
    pub ran: Vec<Stage>,
    pub took_ns: u64,
    /// The deepest any stage reached the card below the run's entry (bytes; `depth::below`).
    pub deepest: usize,
    /// The display as the firmware left it (before the first stage) and as the chain left it (after the last):
    /// the read-only take-over's lines (`livedcn::look_on`), which no stage changes.
    pub display_before: Vec<String>,
    pub display_after: Vec<String>,
    /// Wave 47 (RD): the start in the measurement protocol's form, with the display after the stages of `BETWEEN`.
    pub protocol: Protocol,
}

/// What the start runs on: the card (`livecardboot`) or the fake (`cardbootfake`). The stage calls, facts and
/// looks are the measurement's `Card`; the rest is the boot's.
pub trait Chip: Card {
    fn now_ns(&mut self) -> u64;
    fn sleep_ns(&mut self, ns: u64);
    fn stick_ready(&mut self) -> bool;
    /// Takes the card's stage calls for the run (`livestage::Claim`); false while another call holds them.
    fn claim(&mut self) -> bool;
    /// Gives them back: `gx_bringup`'s looks answer again.
    fn release(&mut self);
    /// After `ih` passed: whether the thread that reads the rings runs.
    fn reader(&mut self) -> Result<(), String>;
    /// The display's read-only look under the start's own hold of the stage calls (`livedcn::look_on`).
    fn look(&mut self) -> Vec<String>;
    /// The last step once the chain stood (`cardup::run` over the card's steps, no step past `deadline`): the
    /// render minor.
    fn up(&mut self, deadline: u64, lines: &mut Vec<String>) -> Result<u32, (Fail, String)>;
}

type Stop = (Fail, String);

/// The start, from the stick's wait to the last stage. Writes nothing to the card but through its stages.
pub fn run(c: &mut dyn Chip, deadline: u64) -> Report {
    let top = depth::stack_at();
    let t0 = c.now_ns();
    let mut r = Report { outcome: Outcome::Up(0), lines: Vec::new(), ups: Vec::new(), ran: Vec::new(), took_ns: 0, deepest: 0, display_before: Vec::new(), display_after: Vec::new(), protocol: Protocol::default() };
    r.outcome = match begin(c, deadline, top, &mut r) {
        Ok(m) => Outcome::Up(m),
        Err((fail, why)) => Outcome::Failed { fail, why },
    };
    r.took_ns = c.now_ns().saturating_sub(t0);
    r
}

/// The outcome's lines, after the last step's.
pub fn end_lines(r: &Report) -> Vec<String> {
    match &r.outcome {
        Outcome::Up(m) => alloc::vec![format!("boot: up on renderD{m}; the IH thread and the thermal taker stay on")],
        Outcome::Failed { fail, why } => {
            let mut v = alloc::vec![format!("boot: stopped ({}): {why}", fail.word())];
            if !r.ran.is_empty() {
                v.push(String::from("boot: nothing more was written; the card stays as the last stage that passed left it; the IH thread and the thermal taker stay on"));
            }
            v
        }
    }
}

fn begin(c: &mut dyn Chip, deadline: u64, top: usize, r: &mut Report) -> Result<u32, Stop> {
    while !c.stick_ready() {
        if !in_time(c.now_ns(), deadline) {
            return Err((Fail::NoStick, format!("{STICK_DIR} did not come within the bound: no firmware, the card was not touched")));
        }
        c.sleep_ns(STICK_POLL_NS);
    }
    if !c.claim() {
        return Err((Fail::Busy, String::from("another call holds the card's stage calls (gx_bringup or the measurement): nothing was touched")));
    }
    let res = preflight(c, r).and_then(|()| {
        r.display_before = c.look();
        chain(c, deadline, top, r)?;
        r.lines.push(format!("boot: the chain stands ({} stages, each equal to Linux's); the card is idle", r.ran.len()));
        r.display_after = c.look();
        // The 780M's rule: no node past the bound.
        if !in_time(c.now_ns(), deadline) {
            return Err((Fail::Late, String::from("past the bound after the chain: no node")));
        }
        c.up(deadline, &mut r.ups)
    });
    c.release();
    res
}

/// Reads only: the measurement's checks, then the cold card (Georg's Reload rule).
fn preflight(c: &mut dyn Chip, r: &mut Report) -> Result<(), Stop> {
    let facts = c.facts();
    r.protocol.head = bootrec::head(c, &facts);
    for (name, check) in messcheck::judge(&facts) {
        match check {
            Ok(what) => r.lines.push(format!("preflight {name}: ok {what}")),
            Err(why) => return Err((Fail::Refused, format!("preflight {name}: {why}; nothing was touched"))),
        }
    }
    let (regs, _) = c.regs().ok_or((Fail::Refused, String::from("the card's register table is not known; nothing was touched")))?;
    let alive = c.stage(Stage::Alive).map_err(|e| (Fail::Refused, format!("the look alive was refused ({e}); nothing was touched")))?;
    r.lines.push(cold(&alive.d.trail, regs.psp.c2pmsg_81)?);
    let mut spent = None;
    c.session(&mut |s| spent = s.boot_before.filter(BootNote::spent));
    if let Some(n) = spent {
        return Err((Fail::Warm, format!("the kernel before this Reload sent to the card's bootloader ({n}): the card comes up again only after a full power-off; nothing was written")));
    }
    Ok(())
}

/// The look `alive`'s first read of `C2PMSG_81` (byte `c2pmsg_81`), as the measurement's preflight judges it: 0 is a
/// cold card; another value, or none, is refused.
pub fn cold(alive: &[Access], c2pmsg_81: u32) -> Result<String, (Fail, String)> {
    match first_read(alive, c2pmsg_81).flatten() {
        Some(0) => Ok(String::from("preflight cold: ok C2PMSG_81 0x00000000, no secure OS runs: the card is as cold as Linux found it")),
        Some(v) => Err((Fail::Warm, format!("C2PMSG_81 is {v:#010x}: a secure OS runs, the card ran since it was switched on (a Reload or a restart without a power-off); it comes up again only after a full power-off; nothing was written"))),
        None => Err((Fail::Warm, String::from("C2PMSG_81 did not read, so the card is not known to be cold; nothing was written"))),
    }
}

fn chain(c: &mut dyn Chip, deadline: u64, top: usize, r: &mut Report) -> Result<(), Stop> {
    let mut watch = Watch::new();
    let mut rec = BootRec::new(c, top);
    for st in RUN {
        if !in_time(c.now_ns(), deadline) {
            return Err((Fail::Late, format!("past the bound before {}: no stage starts", st.name())));
        }
        let took = c.stage(st);
        r.ran.push(st);
        rec.record(c, st, &took, &mut r.protocol);
        if let Ok(t) = &took {
            r.deepest = r.deepest.max(depth::below(top, t.lowest));
        }
        let answers = match messung::next(&took) {
            Next::Stop(plain, detail) => {
                r.protocol.add(&proto::stop_line(st.name(), &plain, &detail));
                if let Ok(t) = &took {
                    r.lines.extend(t.text.lines().map(String::from));
                }
                return Err((Fail::Stage(st), format!("{}: {plain} ({detail})", st.name())));
            }
            Next::Go => {
                r.lines.push(format!("{}: PASS, equal to Linux", st.name()));
                0
            }
            Next::GoWithAnswers(n) => {
                r.lines.push(format!("{}: PASS, equal to Linux; {n} answers of the card are not the trace's", st.name()));
                n
            }
        };
        // The DMUB's wait passes also when it never said ready (Georg 21.11., row `dmub-stop`): its line says which.
        if st == Stage::Dmub
            && let Ok(t) = &took
        {
            r.lines.extend(t.text.lines().filter(|l| l.starts_with("dmub: SCRATCH0")).map(String::from));
        }
        if st == Stage::Ih
            && let Err(e) = c.reader()
        {
            let why = format!("ih passed, but no thread reads the IH rings ({e}): the thermal taker would hear nothing");
            r.protocol.add(&proto::stop_line(st.name(), "kein Faden liest die Meldungen der Karte", &why));
            return Err((Fail::Reader, why));
        }
        let (text, hot) = watch.after(c, st);
        r.lines.extend(text.lines().map(String::from));
        r.protocol.add(&text);
        if let Some((plain, detail)) = hot {
            r.protocol.add(&proto::stop_line(st.name(), &plain, &detail));
            return Err((Fail::Thermal, format!("after {}: {plain} ({detail})", st.name())));
        }
        r.protocol.add(&proto::go_line(st.name(), answers));
        if BETWEEN.contains(&st) {
            r.protocol.between.push((st, c.look()));
        }
    }
    Ok(())
}

/// The text console's line for a start that ended (wave 47 shows it). The Reload rule has its own words.
pub fn console_line(f: Fail) -> String {
    match f {
        Fail::Warm => String::from(WARM_LINE),
        other => crate::hw::boot::failed_line(other.word()),
    }
}

/// Georg's Reload rule in plain words.
pub const WARM_LINE: &str = "Die Grafikkarte lief schon seit dem letzten Einschalten: BitsOS startet sie erst nach einem vollständigen Ausschalten des PC wieder. Textkonsole.";

enum State {
    Running,
    Done(Report),
}

/// Each card's start in this boot (the kernel's is `BOOTS`; tests make their own).
pub struct Boots {
    cards: Mutex<Vec<(Key, State)>>,
}

impl Boots {
    pub const fn new(name: &'static str) -> Boots {
        Boots { cards: Mutex::named(name, Vec::new()) }
    }

    /// The card's start begins; refused when it began in this boot already.
    pub fn begin(&self, key: Key) -> Result<(), String> {
        let mut b = self.cards.lock();
        if b.iter().any(|(k, _)| *k == key) {
            return Err(String::from("the card's start ran in this boot already"));
        }
        b.push((key, State::Running));
        Ok(())
    }

    /// A start whose thread never came: as if it had not begun.
    pub fn forget(&self, key: Key) {
        self.cards.lock().retain(|(k, _)| *k != key);
    }

    pub fn end(&self, key: Key, r: Report) {
        if let Some((_, st)) = self.cards.lock().iter_mut().find(|(k, _)| *k == key) {
            *st = State::Done(r);
        }
    }

    /// The start's report once it ended (a copy; changes nothing).
    pub fn report(&self, key: Key) -> Option<Report> {
        self.cards.lock().iter().find_map(|(k, st)| match st {
            State::Done(r) if *k == key => Some(r.clone()),
            _ => None,
        })
    }

    /// How the card's start went, the IH hooks registered for it, and the hang line once the card hung (`hang`:
    /// its owner's flag, if it has an owner). Changes nothing.
    pub fn answer(&self, key: Key, hooks: &Hooks, hang: Option<&Hang>) -> String {
        let mut s = match self.cards.lock().iter().find(|(k, _)| *k == key).map(|(_, st)| st) {
            None => String::from("boot: the card's start did not run in this boot\n"),
            Some(State::Running) => String::from("boot: the card's start is running\n"),
            Some(State::Done(r)) => render(r),
        };
        if hooks.is_empty() {
            s.push_str("boot: no IH hooks registered\n");
        } else {
            let names: Vec<String> = hooks.names().iter().map(|(c, src, n)| format!("{n} (client {c:#x}, source {src:#x})")).collect();
            s.push_str(&format!("boot: IH hooks: {}\n", names.join(", ")));
        }
        if hang.is_some_and(Hang::is_lost) {
            s.push_str(super::hang::ANSWER_LINE);
            s.push('\n');
        }
        s
    }
}

static BOOTS: Boots = Boots::new("amdgpu.rdna4.boot");

/// The start on a thread of its own (`gpu-card-boot`), bounded from now. The desktop is held from here to the
/// thread's end with the same deadline (`screen`), also when the thread does not start.
pub fn spawn<C: Chip + Send + 'static>(key: Key, index: usize, mut chip: C, bound_ns: u64, screen: &'static dyn Screen) -> Result<(), String> {
    let deadline = chip.now_ns().saturating_add(bound_ns);
    // A start that began in this boot already holds the screen and tells it: this one says nothing to it.
    BOOTS.begin(key)?;
    screen.hold(deadline);
    klog::event!(Info, "gx", "rdna4.boot.start", card = index, bound_s = bound_ns / 1_000_000_000, at_ms = time::now_ns() / 1_000_000);
    sched::spawn("gpu-card-boot", sched::Class::Normal, move || {
        let r = run(&mut chip, deadline);
        finish(key, index, r, screen);
    })
    .map(|_| ())
    .map_err(|e| {
        BOOTS.forget(key);
        let why = format!("no thread: {e:?}");
        klog::event!(Error, "gx", "rdna4.boot.failed", card = index, stage = "thread", after_ms = 0u64, why = why.as_str();
            "the RX 9070 XT's start did not begin: no desktop on it, the text console stays");
        screen.no_gpu(crate::hw::boot::failed_line("thread"));
        why
    })
}

/// The log's event, the answer kept, the desktop told (in this order, as the 780M's `hw::boot`).
fn finish(key: Key, index: usize, r: Report, screen: &dyn Screen) {
    let ms = r.took_ns / 1_000_000;
    let line = match &r.outcome {
        Outcome::Up(m) => {
            klog::event!(Info, "gx", "rdna4.boot.up", card = index, minor = *m, stages = r.ran.len(), after_ms = ms, deepest = r.deepest, at_ms = time::now_ns() / 1_000_000;
                "the RX 9070 XT is up: its chain, its node and its flip stand");
            None
        }
        Outcome::Failed { fail, why } => {
            klog::event!(Error, "gx", "rdna4.boot.failed", card = index, stage = fail.word(), after_ms = ms, why = why.as_str();
                "the RX 9070 XT did not come up: no desktop on it, the text console stays");
            Some(console_line(*fail))
        }
    };
    BOOTS.end(key, r);
    match line {
        None => screen.up(),
        Some(l) => screen.no_gpu(l),
    }
}

/// The kernel's answer for the card (`Boots::answer` over its start, its hooks and its owner's hang flag).
pub fn answer(key: Key) -> String {
    BOOTS.answer(key, &super::ihhooks::HOOKS.of(key), super::owner::get(key).map(|o| &o.hang))
}

/// The kernel's report of the card's start, once it ended (wave 47, RD: the round's views).
pub fn report(key: Key) -> Option<Report> {
    BOOTS.report(key)
}

/// One report; its first line says PASS or FAIL.
pub fn render(r: &Report) -> String {
    let what = match &r.outcome {
        Outcome::Up(m) => format!("PASS: up on renderD{m}"),
        Outcome::Failed { fail, why } => format!("FAIL at {}: {why}", fail.word()),
    };
    let mut s = format!("boot: {what} after {} ms, deepest stage {} bytes below the run\n", r.took_ns / 1_000_000, r.deepest);
    for l in r.lines.iter().chain(&r.ups).chain(&end_lines(r)) {
        s.push_str(l);
        s.push('\n');
    }
    for (when, lines) in [("before the first stage", &r.display_before), ("after the last stage", &r.display_after)] {
        for l in lines {
            s.push_str(&format!("display {when}: {l}\n"));
        }
    }
    s
}

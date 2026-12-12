//! Wave 47 (BW): the fake card's last step for the boot's ktests (`ktests_rdna4boot`): the boot's own
//! `cardup::run` over steps that do on the fake what `livecardboot` does on the card, with the parts the wave-46
//! rigs use (`ktests_rdna4gd::rig`, `ktests_rdna4w46card::joined`): the runtime by `cardrt::make` over the model
//! as the card's mappings, the hang's thread (`cardhang::watch`), the job half with its thread (`jobstart::up`), the
//! node (`cardnode::bring`), and the flip pair on the fake display (`fakeflippair`). What the desktop and the hang's
//! console were told is recorded (`Said`, `Shows`), so no test touches the boot's own screen.

use crate::devs::Key;
use crate::hw::boot::{BOUND_NS, Screen};
use crate::hw::heap::CarveIo;
use crate::ktests_rdna4gd::{FakePm, GTT_TOTAL, NoProgramMaps, RawIo, identity};
use crate::ktests_rdna4join::regs;
use crate::rdna4::cardbootfake::{Clock, FakeChip, MakeSteps};
use crate::rdna4::cardcarve::HdpFlush;
use crate::rdna4::cardgpu::Inputs;
use crate::rdna4::cardhang::{self, Show};
use crate::rdna4::cardnode::{self, CardNode};
use crate::rdna4::cardrt::{self, CardRt, RtInputs};
use crate::rdna4::cardup::{Rt, Steps};
use crate::rdna4::fakedmubring::Knobs;
use crate::rdna4::fakeflippair::{self as fp, Pair};
use crate::rdna4::fakeidlerig::{self, Rig};
use crate::rdna4::fakemodel::Model;
use crate::rdna4::ihhooks::{HOOKS, Table};
use crate::rdna4::jobfake::{BarsOf, FakeBars, FakeCard};
use crate::rdna4::jobhalf::JobHalf;
use crate::rdna4::jobstart::{self, Start};
use crate::rdna4::messfake::Fake;
use crate::rdna4::ownerio::{OwnerIo, RegHdp};
use crate::rdna4::vramheap::SCANOUT_B;
use crate::rdna4::{cardboot, cardinfo};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use ksync::{Mutex, Once, SpinLock};

/// What a start told the desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Told {
    Hold(u64),
    Up,
    NoGpu(String),
}

/// The desktop as a test's start sees it.
pub(crate) struct Said(SpinLock<Vec<Told>>);

impl Said {
    pub(crate) const fn new(name: &'static str) -> Said {
        Said(SpinLock::named(name, Vec::new()))
    }
    pub(crate) fn all(&self) -> Vec<Told> {
        self.0.lock().clone()
    }
}

impl Screen for Said {
    fn hold(&self, until_ns: u64) {
        self.0.lock().push(Told::Hold(until_ns));
    }
    fn up(&self) {
        self.0.lock().push(Told::Up);
    }
    fn no_gpu(&self, line: String) {
        self.0.lock().push(Told::NoGpu(line));
    }
}

/// The hang's screen as a test sees it: its steps in order, the console's lines, and the fake pair given back to A0.
pub(crate) struct Shows {
    steps: SpinLock<Vec<&'static str>>,
    lines: SpinLock<Vec<String>>,
    pair: Once<&'static Pair>,
}

impl Shows {
    pub(crate) fn lines(&self) -> Vec<String> {
        self.lines.lock().clone()
    }
    pub(crate) fn steps(&self) -> Vec<&'static str> {
        self.steps.lock().clone()
    }
    /// Until the hang's thread asked for the picture `n` times, its last step (it runs as soon as the flag is up).
    pub(crate) fn wait_shown(&self, n: usize) -> Result<(), String> {
        let until = time::now_ns() + 5_000_000_000;
        let pictures = || self.steps.lock().iter().filter(|s| **s == "picture").count();
        while pictures() < n {
            if time::now_ns() > until {
                return Err(format!("the hang's thread did in 5 s: {:?}", self.steps()));
            }
            sched::sleep_ns(1_000_000);
        }
        Ok(())
    }
}

impl Show for Shows {
    fn shut(&self) {
        self.steps.lock().push("shut");
    }
    fn picture(&self) -> Result<(), String> {
        self.steps.lock().push("picture");
        let p = self.pair.get().ok_or("no pair")?;
        p.s.restore().map_err(crate::scanout::reg_error_text)
    }
    fn console(&self, line: &str) {
        self.steps.lock().push("console");
        self.lines.lock().push(String::from(line));
    }
}

/// One test's card: what its steps made, in order, kept for the test's looks (leaked, as the boot keeps them).
pub(crate) struct Out {
    pub(crate) key: Key,
    pub(crate) index: usize,
    pub(crate) bars: Once<&'static FakeBars>,
    pub(crate) half: Once<Arc<JobHalf<'static>>>,
    pub(crate) pm: Once<Arc<FakePm>>,
    pub(crate) slot: CardNode,
    pub(crate) pair: Once<&'static Pair>,
    /// Wave 58: the idle path over the fake DMUB's ring beside the pair, when the step armed it.
    pub(crate) idle: Once<&'static Rig>,
    pub(crate) installed: AtomicBool,
    pub(crate) shows: Shows,
    /// The heap's raw windows over the model (`ktests_rdna4ms`: VRAM objects programs map).
    raw: RawIo,
    order: SpinLock<Vec<&'static str>>,
    fail: SpinLock<Option<&'static str>>,
}

impl Out {
    pub(crate) fn new(key: Key, index: usize) -> &'static Out {
        Out::over(key, index, |io, _| Arc::new(NoProgramMaps(io)))
    }
    /// `new` with the heap's raw windows from `raw`, as `ktests_rdna4gd::rig_over`.
    pub(crate) fn over(key: Key, index: usize, raw: RawIo) -> &'static Out {
        Box::leak(Box::new(Out {
            key,
            index,
            bars: Once::new(),
            half: Once::new(),
            pm: Once::new(),
            slot: CardNode::default(),
            pair: Once::new(),
            idle: Once::new(),
            installed: AtomicBool::new(false),
            shows: Shows { steps: SpinLock::named("ktest.rdna4.boot.shown", Vec::new()), lines: SpinLock::named("ktest.rdna4.boot.lines", Vec::new()), pair: Once::new() },
            raw,
            order: SpinLock::named("ktest.rdna4.boot.order", Vec::new()),
            fail: SpinLock::named("ktest.rdna4.boot.fail", None),
        }))
    }
    pub(crate) fn order(&self) -> Vec<&'static str> {
        self.order.lock().clone()
    }
    /// The step `name` refuses (before it does anything).
    pub(crate) fn fail_at(&self, name: &'static str) {
        *self.fail.lock() = Some(name);
    }
    fn step(&self, name: &'static str) -> Result<(), String> {
        self.order.lock().push(name);
        match *self.fail.lock() {
            Some(f) if f == name => Err(format!("the fake's {name} refused (ktest)")),
            _ => Ok(()),
        }
    }
    /// The metrics through the thermal taker: how often it was read.
    pub(crate) fn pm_reads(&self) -> Result<u32, String> {
        let pm = self.pm.get().ok_or("no metrics")?;
        crate::rdna4::cardgpu::CardPm::metrics(&**pm)?;
        Ok(pm.reads.load(Ordering::Acquire))
    }
    /// The node and the job half's thread down (what the card still runs stays held, as on the card).
    pub(crate) fn stop(&self) -> Result<(), String> {
        let node = self.slot.stop();
        if let Some(h) = self.half.get() {
            core::mem::forget(h.stop());
        }
        node.map(|_| ())
    }
}

/// The fake chip whose last step is the boot's own over `out`'s steps.
pub(crate) fn chip(m: Model, out: &'static Out) -> Result<FakeChip, String> {
    let fake = Fake::new(crate::ktests_devs::card_facts(Key::new(0, 4, 0, 0)), m).ok_or("the measured card did not attach")?;
    let mut c = FakeChip::new(Box::new(fake));
    (c.key, c.clock) = (out.key, Clock::Kernel);
    let make: MakeSteps = Box::new(move |fake: &mut Fake| -> Box<dyn Steps + '_> { Box::new(FakeSteps { fake, out }) });
    c.steps = Some(make);
    Ok(c)
}

/// The start's answer once its thread ended.
pub(crate) fn done(key: Key) -> Result<String, String> {
    let until = time::now_ns() + BOUND_NS + 5_000_000_000;
    loop {
        let a = cardboot::answer(key);
        if !a.starts_with("boot: the card's start is running") && !a.starts_with("boot: the card's start did not run") {
            return Ok(a);
        }
        if time::now_ns() > until {
            return Err(format!("the start did not end within its bound: {a}"));
        }
        sched::sleep_ns(10_000_000);
    }
}

struct FakeSteps<'a> {
    fake: &'a mut Fake,
    out: &'static Out,
}

impl FakeSteps<'_> {
    fn bars(&self) -> Result<&'static FakeBars, String> {
        self.out.bars.get().copied().ok_or_else(|| String::from("no runtime"))
    }
}

impl Steps for FakeSteps<'_> {
    fn runtime(&mut self) -> Result<Rt, String> {
        self.out.step("runtime")?;
        let f = &mut *self.fake;
        let (n, _) = regs(&f.att)?;
        let fl = f.s.flush_regs(&n).ok_or("no flush registers")?;
        let l = f.s.layout.clone().ok_or("no layout")?;
        let model = f.m.take().ok_or("no model")?;
        let bars: &'static FakeBars = Box::leak(Box::new(FakeBars::new(model, l.vram_bytes)));
        self.out.bars.get_or_init(|| bars);
        let raw: Arc<dyn CarveIo> = (self.out.raw)(OwnerIo { vram: bars }, bars);
        let hdp: Arc<dyn HdpFlush> = Arc::new(RegHdp { regs: bars, hdp: fl.hdp, memsize: fl.memsize, hang: &bars.hang });
        let bar0 = f.facts.bar0.ok_or("no BAR0")?;
        let arc = Arc::new(cardrt::make(&mut f.s, &n, RtInputs { bar0, raw, hdp, tcc: 32, gtt_total: GTT_TOTAL })?);
        let kept: &'static CardRt = Box::leak(Box::new(arc.clone()));
        Ok(Rt { arc, kept })
    }
    fn hooks(&self) -> (Key, &'static Table) {
        (self.out.key, &HOOKS)
    }
    fn watch(&mut self) -> Result<(), String> {
        self.out.step("watch")?;
        cardhang::watch(&self.bars()?.hang, self.out.index, &self.out.shows)
    }
    fn node(&mut self, rt: &Rt) -> Result<(u32, Vec<String>), String> {
        self.out.step("node")?;
        let bars = self.bars()?;
        let f = &mut *self.fake;
        let (n, hdp) = regs(&f.att)?;
        let facts = cardinfo::facts(&f.s, &f.att, &f.facts)?;
        let l = f.s.layout.clone().ok_or("no layout")?;
        let fl = f.s.flush_regs(&n).ok_or("no flush registers")?;
        let parts = jobstart::take(&mut f.s)?;
        let mut ih = f.s.nb.ih.take().ok_or("no IH in the session")?;
        let thermal = core::mem::take(&mut ih.reader.thermal);
        let gfx = match f.s.late.gfxoff_if_made().cloned() {
            Some(g) => Some((g, bars.lend(|m| m.regs.clone())?)),
            None => None,
        };
        let pm = Arc::new(FakePm { bars, thermal: Mutex::named("ktest.rdna4.boot.thermal", thermal), reads: Default::default(), gfx });
        self.out.pm.get_or_init(|| pm.clone());
        let card: &'static FakeCard<'static> = Box::leak(Box::new(FakeCard::new(bars, l.mc_base, ih, n.clone(), &HOOKS, self.out.key)));
        let s = Start { rt: rt.kept, card: Box::new(card), hang: &bars.hang, index: self.out.index, n, hdp, table: &HOOKS, key: self.out.key };
        let (half, rungs) = jobstart::up(parts, s)?;
        self.out.half.get_or_init(|| half.clone());
        let i = Inputs { rt: rt.arc.clone(), bars: Arc::new(BarsOf(bars)), pm, facts, mc_base: l.mc_base, flush: fl, pci: identity(&f.facts), disc: f.att.discovery.clone(), vram_bytes: f.att.vram_bytes, gop: None };
        cardnode::bring(i, half, rungs, &self.out.slot, u32::try_from(self.out.index).ok())
    }
    fn flip(&mut self, rt: &Rt) -> Result<String, String> {
        self.out.step("flip")?;
        let b = rt.kept.mem.heap.lock().named(SCANOUT_B).map(|(_, o)| o.range.clone()).ok_or("the heap holds no scanout B")?;
        if b != fp::scanout_b()? {
            return Err(format!("the runtime's scanout B {b:x?} is not where the fake display's plan puts it"));
        }
        let p: &'static Pair = Box::leak(Box::new(fp::pair(|_, _| {})?));
        self.out.pair.get_or_init(|| p);
        self.out.shows.pair.get_or_init(|| p);
        self.out.installed.store(true, Ordering::Release);
        Ok(format!("the flip stands on OTG{} with {} pipes; the fake's flip engine", p.s.otg(), p.hubps.len()))
    }
    /// The real step over the fake card's model (`dalrun::on_card`), its table in the runtime's heap.
    fn dal(&mut self, rt: &Rt) -> Result<String, String> {
        self.out.step("dal")?;
        let bars = self.bars()?;
        let f = &mut *self.fake;
        let (n, _) = regs(&f.att)?;
        let fl = f.s.flush_regs(&n).ok_or("no flush registers")?;
        let mc = f.s.layout.as_ref().ok_or("no layout")?.mc_base;
        let map = crate::rdna4::dcnmap::DcnMap::from_disc(&f.att.discovery).ok_or("no display in the table")?;
        let range = crate::rdna4::dalrun::table_object(&rt.kept.mem.heap)?;
        let ctx = crate::rdna4::dcnlit::Ctx { vram_bytes: f.att.vram_bytes, mc_base: Some(mc), gop: None };
        let trace = alloc::boxed::Box::new(crate::rdna4::dalrun::Trace::linux()?);
        let st = bars.lend(|m| {
            let (r, bytes) = (m.regs.clone(), m.vram_bytes());
            crate::rdna4::dalrun::on_card(&mut crate::rdna4::guard::Mc { hw: m, base: mc, bytes }, &r, &map, ctx, &trace, mc + range.start, (fl.hdp, fl.memsize))
        })?;
        let line = st.describe();
        f.s.dal = st;
        Ok(line)
    }
    /// The boot's idle step on the fake: the inputs as `cardidle` takes them (the session's DMUB, the step dal's
    /// answers, the card's revision, the pair), armed over the fake DMUB's ring; no thread (the tests drive the ISM).
    fn idle(&mut self) -> Result<String, String> {
        self.out.step("idle")?;
        let p = *self.out.pair.get().ok_or("no flip pair")?;
        let d = &self.fake.s.dmub;
        let i = crate::rdna4::dcnidle::Inputs {
            dmub_passed: d.passed,
            dmub_unsupported: d.unsupported,
            dmub_ready: d.ready.is_some(),
            told: crate::rdna4::idleseam::of(&self.fake.s.dal),
            rev_id: self.fake.att.rev_id,
            ..fakeidlerig::inputs(p)
        };
        let rig: &'static Rig = Box::leak(Box::new(fakeidlerig::rig_with(p, &i, Knobs::trace())?));
        self.out.idle.get_or_init(|| rig);
        Ok(format!("the fake DMUB's idle path is armed ({} ways)", rig.plan.ways))
    }
    /// No thread on the fake card: its GFXOFF as the late stage left it (the host tests drive the Allow).
    fn power(&mut self) -> Result<String, String> {
        self.out.step("power")?;
        let g = self.fake.s.late.gfxoff_if_made().ok_or("the late stage did not run")?;
        Ok(format!("the fake card's {}", g.describe()))
    }
}

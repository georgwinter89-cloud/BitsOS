//! Wave 47 (BW) on the host: who installs gopfb's flip engine on both machines (`consoleslot`: the GPU that shows
//! the console's picture); the start's last step in its order with each stop's own words (`cardup::run` through
//! `cardboot::run` on the fake card, the steps scripted here); the stage calls a card keeps once its runtime stands.
//! The steps over the fake card itself (threads, node, flip) are the ktests `gx.rdna4.boot.*`.

use super::devs::KEY_780M;
use crate::attach::Gop;
use crate::devs::{Family, Key, Registry, Seen};
use crate::ktests_rdna4join as k;
use crate::rdna4::cardboot::{self, Fail, Outcome};
use crate::rdna4::cardbootfake::{FakeChip, MakeSteps};
use crate::rdna4::cardrt::CardRt;
use crate::rdna4::cardup::{Rt, Steps};
use crate::rdna4::fakefiles::model;
use crate::rdna4::ihhooks::{HOOKS, Table};
use crate::rdna4::livestage::after_up;
use crate::rdna4::messfake::Fake;
use super::messung::fake;
use crate::rdna4::stage::Stage;
use crate::{consoleslot, hw::boot::BOUND_NS};
use ksync::OnceRef;
use rdna4_core::card::CARD_A;
use std::boxed::Box;
use std::string::String;
use std::sync::{Arc, Mutex};
use std::vec;
use std::vec::Vec;

fn the_card() -> Seen {
    Seen { key: Key::new(0, CARD_A.at.bus, CARD_A.at.device, CARD_A.at.function), family: Family::Rdna4, bar0: Some((CARD_A.bar0_base, CARD_A.bar0_bytes)) }
}
fn the_780m() -> Seen {
    Seen { key: KEY_780M, family: Family::Phoenix, bar0: Some((0xD0_0000_0000, 256 << 20)) }
}
fn gop_in(s: &Seen) -> Option<Gop> {
    s.bar0.map(|(phys, _)| Gop { phys, bytes: 2560 * 1440 * 4 })
}
/// Which family's device takes the console in a registry of `seen` with the GOP in `gop`'s BAR0.
fn console_of(seen: Vec<Seen>, gop: Option<Gop>) -> Vec<Family> {
    let r = Registry::build(seen.into_iter().map(|s| (s, None)).collect(), gop);
    r.all().iter().filter(|d| d.display).map(|d| d.family).collect()
}

#[test]
fn the_gpu_that_shows_the_firmwares_picture_takes_the_flip_slot() {
    // The Mini-PC: the 780M shows it. The Gaming-PC: the card. Both in one machine: the one whose BAR0 holds it.
    assert_eq!(console_of(vec![the_780m()], gop_in(&the_780m())), vec![Family::Phoenix]);
    assert_eq!(console_of(vec![the_card()], gop_in(&the_card())), vec![Family::Rdna4]);
    assert_eq!(console_of(vec![the_780m(), the_card()], gop_in(&the_card())), vec![Family::Rdna4]);
    assert_eq!(console_of(vec![the_card(), the_780m()], gop_in(&the_780m())), vec![Family::Phoenix]);
    // QEMU: no GPU of the driver, or none whose BAR holds the picture: nobody.
    assert_eq!(console_of(Vec::new(), None), Vec::<Family>::new());
    assert_eq!(console_of(vec![the_card()], Some(Gop { phys: 0x8000_0000, bytes: 4096 })), Vec::<Family>::new());
}

/// An engine of a test's own (no card's, no 780M's).
pub(super) struct Engine;
impl gopfb::fbdev::flip::ScanoutFlip for Engine {
    fn ready(&self) -> bool {
        false
    }
    fn active(&self) -> bool {
        false
    }
    fn present_shown(&self, _: &[u32], _: u32, _: (u32, u32, u32, u32)) -> Result<devmodel::display::Fence, devmodel::DevError> {
        Err(devmodel::DevError::Unsupported)
    }
    fn begin(&self, _: &[u32], _: u32) -> Result<&dyn devmodel::display::DisplayDevice, gopfb::fbdev::flip::FlipError> {
        Err(gopfb::fbdev::flip::FlipError::Off)
    }
    fn commit(&self) -> Result<u64, gopfb::fbdev::flip::FlipError> {
        Err(gopfb::fbdev::flip::FlipError::Off)
    }
    fn wait(&self, _: u64) -> Result<(), gopfb::fbdev::flip::FlipError> {
        Err(gopfb::fbdev::flip::FlipError::Off)
    }
    fn vblank(&self) -> Option<gopfb::fbdev::flip::Vblank> {
        None
    }
}
static CARD_ENGINE: Engine = Engine;
static APU_ENGINE: Engine = Engine;
/// gopfb's one slot, as `gopfb::fbdev::flip::install` keeps it (a slot of this test's own).
static SLOT: OnceRef<dyn gopfb::fbdev::flip::ScanoutFlip> = OnceRef::new();
static CALLS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
fn card_install() -> Result<(), &'static str> {
    CALLS.lock().unwrap().push("card");
    if SLOT.set(&CARD_ENGINE) { Ok(()) } else { Err("the card's: the slot is taken") }
}
fn apu_install() -> Result<(), &'static str> {
    CALLS.lock().unwrap().push("780m");
    if SLOT.set(&APU_ENGINE) { Ok(()) } else { Err("the 780M's: the slot is taken") }
}

#[test]
fn a_gpu_that_does_not_show_the_console_never_touches_the_slot_in_either_order() {
    let r = Registry::build(vec![(the_780m(), None), (the_card(), None)], gop_in(&the_card()));
    let apu = r.first(Family::Phoenix).unwrap();
    let card = r.first(Family::Rdna4).unwrap();
    // The 780M's probe first (it runs at the PCI bind, before the card's start): refused, its install not called.
    let e = consoleslot::take(apu, apu_install).unwrap_err();
    assert!(e.contains("does not show the firmware's picture"), "{e}");
    assert!(CALLS.lock().unwrap().is_empty() && SLOT.get().is_none());
    consoleslot::take(card, card_install).unwrap();
    assert!(SLOT.get().is_some_and(|e| core::ptr::addr_eq(e, &CARD_ENGINE)));
    // Then the other order: the 780M after the card, still refused; and a second install of the card meets the slot taken.
    assert!(consoleslot::take(apu, apu_install).is_err());
    assert_eq!(consoleslot::take(card, card_install).unwrap_err(), "the card's: the slot is taken");
    assert_eq!(*CALLS.lock().unwrap(), ["card", "card"]);
}

#[test]
fn once_the_runtime_stands_only_the_looks_run() {
    for st in Stage::ALL {
        assert!(after_up(false, st, "card0").is_ok(), "{}: refused before the runtime", st.name());
        let r = after_up(true, st, "card0");
        assert_eq!(r.is_ok(), [Stage::Alive, Stage::Bootloader, Stage::State].contains(&st), "{}: {r:?}", st.name());
    }
    let e = after_up(true, Stage::Destroy, "card0").unwrap_err();
    assert!(e.starts_with("card0: Die Karte läuft für die Arbeitsfläche; Stufe destroy") && e.contains("vollständigem Ausschalten"), "{e}");
}

/// Steps over the fake card's runtime that refuse at `fail` and record what they were asked.
struct Scripted<'a> {
    fake: &'a mut Fake,
    key: Key,
    fail: Option<&'static str>,
    asked: Arc<Mutex<Vec<&'static str>>>,
}

impl Scripted<'_> {
    fn step(&self, name: &'static str) -> Result<(), String> {
        self.asked.lock().unwrap().push(name);
        if self.fail == Some(name) { Err(std::format!("{name} refused")) } else { Ok(()) }
    }
}

impl Steps for Scripted<'_> {
    fn runtime(&mut self) -> Result<Rt, String> {
        self.step("runtime")?;
        let (n, _) = k::regs(&self.fake.att)?;
        let bar0 = self.fake.facts.bar0.ok_or("no BAR0")?;
        let i = crate::rdna4::cardrt::RtInputs { bar0, raw: Arc::new(crate::rdna4::fakebar::FakeBar::new()), hdp: Arc::new(crate::rdna4::fakebar::CountingHdp::default()), tcc: 32, gtt_total: 64 << 20 };
        let arc = Arc::new(crate::rdna4::cardrt::make(&mut self.fake.s, &n, i)?);
        let kept: &'static CardRt = Box::leak(Box::new(arc.clone()));
        Ok(Rt { arc, kept })
    }
    fn hooks(&self) -> (Key, &'static Table) {
        (self.key, &HOOKS)
    }
    fn watch(&mut self) -> Result<(), String> {
        self.step("watch")
    }
    fn node(&mut self, _: &Rt) -> Result<(u32, Vec<String>), String> {
        self.step("node")?;
        Ok((139, vec![String::from("node: the scripted proof")]))
    }
    fn flip(&mut self, _: &Rt) -> Result<String, String> {
        self.step("flip")?;
        Ok(String::from("the scripted flip"))
    }
    fn dal(&mut self, _: &Rt) -> Result<String, String> {
        self.step("dal")?;
        Ok(String::from("the scripted display's word"))
    }
    fn idle(&mut self) -> Result<String, String> {
        self.step("idle")?;
        Ok(String::from("the scripted idle optimisation"))
    }
    fn power(&mut self) -> Result<String, String> {
        self.step("power")?;
        Ok(String::from("the scripted power management"))
    }
}

fn start(key: u8, fail: Option<&'static str>) -> (cardboot::Report, Vec<&'static str>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mut c = FakeChip::new(Box::new(fake(model())));
    c.key = Key::new(0, key, 0, 0);
    let (a, card) = (asked.clone(), c.key);
    let make: MakeSteps = Box::new(move |fake: &mut Fake| -> Box<dyn Steps + '_> { Box::new(Scripted { fake, key: card, fail, asked: a }) });
    c.steps = Some(make);
    let r = cardboot::run(&mut c, BOUND_NS);
    let got = asked.lock().unwrap().clone();
    (r, got)
}

#[test]
fn the_last_step_runs_in_linuxs_order_after_the_chain() {
    let (r, asked) = start(0xA1, None);
    assert_eq!(r.outcome, Outcome::Up(139), "{}", r.lines.join("\n"));
    assert_eq!(asked, ["runtime", "watch", "node", "flip", "dal", "idle", "power"]);
    assert!(r.lines.last().is_some_and(|l| l.starts_with("boot: the chain stands (23 stages")), "the chain's line ends the chain's lines: {:?}", r.lines.last());
    assert_eq!(r.ups[0], "up: the runtime stands (the chain's VRAM heap, the client VMs, the fence and fault hooks)");
    assert_eq!(&r.ups[1..], ["node: the scripted proof", "up: the node answers on renderD139", "up: the scripted flip", "up: the scripted display's word", "up: the scripted idle optimisation", "up: the scripted power management"]);
    assert_eq!(cardboot::end_lines(&r), ["boot: up on renderD139; the IH thread and the thermal taker stay on"]);
    // The report's text: the chain's lines, the last step's, the outcome's, in this order.
    let text = cardboot::render(&r);
    let (chain, up, end) = (text.find("boot: the chain stands").unwrap(), text.find("up: the runtime stands").unwrap(), text.find("boot: up on renderD139;").unwrap());
    assert!(chain < up && up < end, "{text}");
    let names: Vec<&str> = HOOKS.of(Key::new(0, 0xA1, 0, 0)).names().iter().map(|(_, _, n)| *n).collect();
    assert!(!names.is_empty(), "the runtime's hooks were not registered under the card's key");
    assert!(cardboot::render(&r).starts_with("boot: PASS: up on renderD139"));
    assert!(r.lines.iter().any(|l| l.starts_with("dmub: SCRATCH0 0x00000083 after ")), "the DMUB's line: {}", r.lines.join("\n"));
}

#[test]
fn each_step_that_stops_has_its_own_words_and_nothing_after_it_runs() {
    for (key, step, fail, after) in [(0xA2, "runtime", Fail::Runtime, 1), (0xA3, "watch", Fail::Watch, 2), (0xA4, "node", Fail::Node, 3), (0xA5, "flip", Fail::Flip, 4)] {
        let (r, asked) = start(key, Some(step));
        let Outcome::Failed { fail: got, why } = &r.outcome else { panic!("{step}: the start passed") };
        assert_eq!(*got, fail, "{step}: {why}");
        assert_eq!(asked.len(), after, "{step}: {asked:?}");
        assert!(cardboot::end_lines(&r).last().unwrap().starts_with("boot: nothing more was written"), "{step}: {:?}", cardboot::end_lines(&r));
        assert_eq!(cardboot::console_line(fail), crate::hw::boot::failed_line(fail.word()));
    }
    let lines: Vec<String> = [Fail::Runtime, Fail::Watch, Fail::Node, Fail::Flip, Fail::Warm].iter().map(|f| cardboot::console_line(*f)).collect();
    for (i, l) in lines.iter().enumerate() {
        assert!(lines[i + 1..].iter().all(|o| o != l), "two stops share the line {l}");
    }
}

#[test]
fn no_node_and_no_flip_start_past_the_bound() {
    for (key, late_at, asked_before, words) in [(0xA6, 1, ["runtime", "watch"].as_slice(), "before the node: no node"), (0xA7, 2, ["runtime", "watch", "node"].as_slice(), "before the flip: renderD139 stays")] {
        // The chain with no steps: its session is kept for the last step run here with a bound that passes.
        let mut c = FakeChip::new(Box::new(fake(model())));
        c.key = Key::new(0, key, 0, 0);
        assert_eq!(cardboot::run(&mut c, BOUND_NS).outcome, Outcome::Up(crate::rdna4::cardbootfake::KEPT));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let mut s = Scripted { fake: &mut c.fake, key: c.key, fail: None, asked: asked.clone() };
        let mut looks = 0;
        let mut in_time = || {
            looks += 1;
            looks < late_at
        };
        let mut lines = Vec::new();
        let r = crate::rdna4::cardup::run(&mut s, &mut in_time, &mut lines);
        let Err((Fail::Late, why)) = r else { panic!("late at {late_at}: {r:?}") };
        assert!(why.contains(words), "{why}");
        assert_eq!(*asked.lock().unwrap(), asked_before);
    }
}

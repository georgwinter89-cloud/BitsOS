//! Wave 45, item RT: the card's start at boot on the fake card (`cardboot::Chip` over `messfake::Fake`), for the host
//! tests and the ktest `gx.rdna4.cardboot`: every stage through `stage::run` as the card's glue calls it, the
//! card's stage calls held by a real `livestage::Claim`, a clock that is the kernel's or moves a fixed step at each
//! look, a stick that comes after a number of looks, a reader that runs or not, and a change of the model made
//! behind the driver's back just before one stage (a card that misbehaves there). Wave 47: the start's last step
//! (`Chip::up`) runs the boot's own `cardup::run` over steps a test makes from the fake after the chain (`steps`);
//! without them the chain's session is kept for the test's own rig and the start answers `KEPT`.

use super::cardboot::{Chip, Fail};
use super::cardup::{self, Steps};
use super::fakemodel::Model;
use super::livestage::Claim;
use super::messcheck::Facts;
use super::messfake::Fake;
use super::messung::{Card, Took};
use super::regs14::Regs14;
use super::session::Session;
use super::stage::Stage;
use super::thermal::Look;
use crate::devs::Key;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

pub enum Clock {
    /// Moves `step` ns at each look; sleeps move it too.
    Fake { now: u64, step: u64 },
    Kernel,
}

/// A change of the model just before a stage's call.
pub type Meddle = Box<dyn FnMut(&mut Model) + Send>;

/// The last step's seam, made from the fake once the chain stood.
pub type MakeSteps = Box<dyn for<'a> FnOnce(&'a mut Fake) -> Box<dyn Steps + 'a> + Send>;

/// What `up` answers without steps: no render minor (those start at 128).
pub const KEPT: u32 = 0;

pub struct FakeChip {
    pub fake: Box<Fake>,
    pub clock: Clock,
    /// Looks at the stick until it is there.
    pub stick_in: u32,
    pub stick_looks: u32,
    /// The card's stage calls, held from the claim to the release (`key`'s).
    pub key: Key,
    pub claim: Option<Claim>,
    /// Whether the IH thread is said to run once `ih` passed.
    pub reader: Result<(), String>,
    pub before: Option<(Stage, Meddle)>,
    /// How often the start asked whether the reader runs.
    pub reader_asked: u32,
    /// The last step's steps (None: the session is kept for the test).
    pub steps: Option<MakeSteps>,
}

impl FakeChip {
    pub fn new(fake: Box<Fake>) -> FakeChip {
        let key = fake.facts.key;
        FakeChip { fake, clock: Clock::Fake { now: 0, step: 1_000_000 }, stick_in: 0, stick_looks: 0, key, claim: None, reader: Ok(()), before: None, reader_asked: 0, steps: None }
    }
}

impl Card for FakeChip {
    fn facts(&mut self) -> Facts {
        self.fake.facts()
    }
    fn stage(&mut self, st: Stage) -> Result<Took, String> {
        if self.claim.is_none() {
            return Err(String::from("the card's stage calls are not held by the start"));
        }
        if let (Some((at, meddle)), Some(m)) = (self.before.as_mut(), self.fake.m.as_mut())
            && *at == st
        {
            meddle(m);
        }
        self.fake.stage(st)
    }
    fn snapshot(&mut self) -> String {
        self.fake.snapshot()
    }
    fn regs(&mut self) -> Option<(Regs14, u64)> {
        self.fake.regs()
    }
    fn session(&mut self, f: &mut dyn FnMut(&Session)) {
        self.fake.session(f)
    }
    fn thermal(&mut self) -> Look {
        self.fake.thermal()
    }
}

impl Clock {
    /// A look at the clock (the fake one moves its step).
    pub fn now_ns(&mut self) -> u64 {
        match self {
            Clock::Fake { now, step } => {
                *now += *step;
                *now
            }
            Clock::Kernel => time::now_ns(),
        }
    }
}

impl Chip for FakeChip {
    fn now_ns(&mut self) -> u64 {
        self.clock.now_ns()
    }
    fn sleep_ns(&mut self, ns: u64) {
        match &mut self.clock {
            Clock::Fake { now, .. } => *now += ns,
            Clock::Kernel => sched::sleep_ns(ns),
        }
    }
    fn stick_ready(&mut self) -> bool {
        self.stick_looks += 1;
        self.stick_looks > self.stick_in
    }
    fn claim(&mut self) -> bool {
        self.claim = Claim::take(self.key);
        self.claim.is_some()
    }
    fn release(&mut self) {
        self.claim = None;
    }
    fn reader(&mut self) -> Result<(), String> {
        self.reader_asked += 1;
        self.reader.clone()
    }
    /// The fake display (`fakedcn`) through the model's registers, as the card's look reads BAR5.
    fn look(&mut self) -> Vec<String> {
        let (disc, vram) = (&self.fake.att.discovery, self.fake.att.vram_bytes);
        let gop = Some((0, super::fakefiles::PICTURE));
        match self.fake.m.as_mut() {
            Some(m) => super::livedcn::look_on(m, disc, vram, gop).1,
            None => alloc::vec![String::from("display: the model is inside a stage call; nothing read")],
        }
    }
    fn up(&mut self, deadline: u64, lines: &mut Vec<String>) -> Result<u32, (Fail, String)> {
        match self.steps.take() {
            Some(make) => {
                let clock = &mut self.clock;
                cardup::run(&mut *make(&mut self.fake), &mut || crate::hw::boot::in_time(clock.now_ns(), deadline), lines)
            }
            None => {
                lines.push(String::from("fake: the chain's session is kept for the test's rig: no runtime, no node"));
                Ok(KEPT)
            }
        }
    }
}

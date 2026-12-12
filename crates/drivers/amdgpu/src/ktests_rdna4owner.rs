//! Wave 45, item RT, in the kernel: the RX 9070 XT's start at boot (`rdna4::cardboot`) on the fake card under the
//! kernel's locks, clock and stack: the whole chain and the rungs, each stage within the stage budget below the
//! start's entry, the card idle and its stage calls given back; a warm card refused after the one look; a stage
//! that stops ends the start with the IH still on; the start on its own thread, once per boot, and its answer. And the card's owner (`rdna4::owner`) with the real mappings on
//! devices QEMU has: made once however often it is asked, reads through it map nothing more, and the stages' write
//! through its write-combined window reads back; its runtime is made once, a failed make kept.

use crate::devs::Key;
use crate::rdna4::attach::BarFact;
use crate::rdna4::cardboot::{self, Fail, Outcome};
use crate::rdna4::cardbootfake::{Clock, FakeChip};
use crate::rdna4::fakefiles::{model, warm};
use crate::rdna4::fakemodel::{Model, STAGE_STACK};
use crate::rdna4::livestage::Claim;
use crate::rdna4::messfake::{Fake, Spoil};
use crate::rdna4::messung::RUN;
use crate::rdna4::owner::{self, Owner, Slot};
use crate::rdna4::stage::Stage;
use alloc::boxed::Box;
use ktest::kassert;

/// The stage calls are held under a key no device of a QEMU boot has.
const HELD: Key = Key::new(0, 0x7d, 0, 0);

fn chip(m: Model) -> Result<FakeChip, &'static str> {
    let fake = Fake::new(crate::ktests_devs::card_facts(Key::new(0, 4, 0, 0)), m).ok_or("the measured card did not attach")?;
    let mut c = FakeChip::new(Box::new(fake));
    (c.key, c.clock) = (HELD, Clock::Kernel);
    Ok(c)
}

fn cardboot() -> ktest::TestResult {
    let mut c = chip(model())?;
    let deadline = time::now_ns() + crate::hw::boot::BOUND_NS;
    let r = cardboot::run(&mut c, deadline);
    kassert!(r.outcome == Outcome::Up(crate::rdna4::cardbootfake::KEPT), "the start stopped: {:?}", r.outcome);
    kassert!(r.ran == RUN, "the stages: {:?}", r.ran);
    kassert!(r.deepest > 0 && r.deepest <= STAGE_STACK, "a stage reached the card {} bytes below the start (budget {STAGE_STACK})", r.deepest);
    let m = c.fake.m.as_ref().ok_or("the model was lost")?;
    kassert!(m.refused.is_empty(), "the model refused: {:?}", m.refused.first());
    kassert!(m.quiet().is_ok(), "the card is not idle: {:?}", m.quiet());
    kassert!(Claim::take(HELD).is_some(), "the card's stage calls were not given back");
    // A warm card: the one look, nothing written.
    let mut c = chip(warm())?;
    let r = cardboot::run(&mut c, time::now_ns() + crate::hw::boot::BOUND_NS);
    kassert!(matches!(r.outcome, Outcome::Failed { fail: Fail::Warm, .. }), "a warm card: {:?}", r.outcome);
    kassert!(c.fake.calls.len() == 1 && c.fake.calls[0].0 == Stage::Alive, "a warm card: {:?}", c.fake.calls);
    kassert!(c.fake.m.as_ref().is_some_and(|m| m.writes.is_empty()), "a write reached the warm card");
    // A difference in gchub: the start ends there, nothing after it is asked, the IH and the taker stay.
    let mut c = chip(model())?;
    c.fake.spoil = Some(Spoil { stage: Stage::GcHub, byte: 0x2825 * 4, nth: 1, xor: 0x10 });
    let r = cardboot::run(&mut c, time::now_ns() + crate::hw::boot::BOUND_NS);
    kassert!(matches!(r.outcome, Outcome::Failed { fail: Fail::Stage(Stage::GcHub), .. }), "the injected difference: {:?}", r.outcome);
    kassert!(c.fake.calls.last().is_some_and(|(s, _)| *s == Stage::GcHub), "a stage after the stop was asked");
    let ih = c.fake.s.nb.ih.as_ref().ok_or("the IH went")?;
    kassert!(ih.reader.thermal.alert_armed, "the thermal taker is off after the stop");
    // On a thread of its own, as the boot starts it: once per boot, its answer after it ended.
    let spawned = Key::new(0, 0x7b, 0, 0);
    let mut c = chip(model())?;
    c.key = spawned;
    static SAID: crate::ktests_rdna4bootrig::Said = crate::ktests_rdna4bootrig::Said::new("ktest.rdna4.cardboot.said");
    cardboot::spawn(spawned, 0, c, crate::hw::boot::BOUND_NS, &SAID)?;
    kassert!(chip(model()).map_err(|_| ()).and_then(|c| cardboot::spawn(spawned, 0, c, crate::hw::boot::BOUND_NS, &SAID).map_err(|_| ())).is_err(), "a second start in this boot");
    let until = time::now_ns() + crate::hw::boot::BOUND_NS + 5_000_000_000;
    let mut a = cardboot::answer(spawned);
    while a.starts_with("boot: the card's start is running") && time::now_ns() < until {
        sched::sleep_ns(10_000_000);
        a = cardboot::answer(spawned);
    }
    // Wave 47: the chain, then the fake's last step that keeps the session (`cardbootfake::KEPT`).
    kassert!(a.starts_with("boot: PASS: up on renderD0"), "the thread's start: {}", a.lines().next().unwrap_or(""));
    let told = SAID.all();
    kassert!(matches!(told.as_slice(), [crate::ktests_rdna4bootrig::Told::Hold(_), crate::ktests_rdna4bootrig::Told::Up]), "what the desktop was told: {told:?}");
    kassert!(a.contains("boot: no IH hooks registered") && !a.contains(crate::rdna4::hang::ANSWER_LINE), "{a}");
    kassert!(Claim::take(spawned).is_some(), "the thread did not give the card's stage calls back");
    Ok(())
}
ktest::ktest!("gx.rdna4.cardboot", Safe, cardboot);

/// The owner's real mappings over devices QEMU has: the HPET's page stands for BAR5 and BAR2 (uncached, read only),
/// QEMU's framebuffer for BAR0 (write-combined, as the boot's own mapping of it, so no second type).
fn owner_maps() -> ktest::TestResult {
    const HPET: u64 = 0xfed0_0000;
    static SLOT: Slot<Owner> = Slot::new("ktest.rdna4.owner");
    let (_, phys, size) = mm::kernel_tables::framebuffer().ok_or("no framebuffer in this QEMU")?;
    let page = BarFact { phys: HPET, bytes: 4096, is64: false, prefetch: false };
    let fb = BarFact { phys, bytes: size.min(2 << 20) & !0xFFF, is64: true, prefetch: true };
    let key = Key::new(0, 0x7c, 0, 0);
    let before = mm::vmap::stats().ok_or("no vmap")?;
    let o = SLOT.get_or_make(key, || owner::map(0, fb, page, page))?;
    let made = mm::vmap::stats().ok_or("no vmap")?;
    kassert!(made.windows == before.windows + 1, "the owner's BAR0 window: {} windows before, {} after", before.windows, made.windows);
    kassert!(o.doorbells().size() == 4096 && o.bar5().size() == 4096 && o.vram().len() == fb.bytes, "the sizes");
    let mut buf = [0u8; 12];
    for _ in 0..100 {
        let again = SLOT.get_or_make(key, || Err(alloc::string::String::from("made a second time")))?;
        kassert!(core::ptr::eq(again, o), "a second owner");
        kassert!(again.bar5().read32(0).is_ok_and(|c| c != 0 && c != u32::MAX), "the HPET's capabilities");
        kassert!(crate::rdna4::vramio::read(again.vram(), 4, &mut buf), "a read of VRAM");
    }
    // The runtime is made once and a failed make is kept for the boot, as the owner's own.
    const NO_CHAIN: &str = "no chain ran in this QEMU";
    kassert!(o.runtime(|| Err(alloc::string::String::from(NO_CHAIN))).err().map(|e| e.as_str()) == Some(NO_CHAIN), "the runtime's failed make");
    kassert!(o.runtime(|| Err(alloc::string::String::from("made a second time"))).err().map(|e| e.as_str()) == Some(NO_CHAIN), "the runtime was made a second time");
    // The stages' write through the write-combined window, with a tail: drained, read back, and what it wrote
    // reads again; then the framebuffer's bytes as they were.
    let mut was = [0u8; 8];
    kassert!(crate::rdna4::vramio::read(o.vram(), 4096, &mut was), "a read of the framebuffer");
    let new = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
    kassert!(crate::rdna4::vramio::write(o.vram(), 4096, &new), "a write through the window");
    let mut now = [0u8; 8];
    kassert!(crate::rdna4::vramio::read(o.vram(), 4096, &mut now), "the read after the write");
    kassert!(now[..6] == new && now[6..] == was[6..], "the write read back as {now:02x?} (was {was:02x?})");
    kassert!(crate::rdna4::vramio::write(o.vram(), 4096, &was), "the framebuffer's bytes back");
    kassert!(!crate::rdna4::vramio::write(o.vram(), 4098, &new), "an unaligned start was written");
    let after = mm::vmap::stats().ok_or("no vmap")?;
    kassert!((after.windows, after.pages_2m, after.pages_4k) == (made.windows, made.pages_2m, made.pages_4k), "reads through the owner mapped: {made:?} -> {after:?}");
    Ok(())
}
ktest::ktest!("gx.rdna4.owner_maps", QemuOnly, owner_maps);

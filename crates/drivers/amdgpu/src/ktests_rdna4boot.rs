//! Wave 47 (BW), in the kernel: the RX 9070 XT's start at boot as the boot runs it (`cardboot::spawn` on its own
//! thread, the boot's `cardup::run` as its last step), on the fake card: the chain, the runtime made once, the IH
//! hooks under the card's key, the hang's thread, the job half with its thread, the backend's proof, the node at
//! `renderD<128 + place>`, the flip, and what the desktop was told in its order (`hw::boot::Screen`, recorded here
//! so no test touches the boot's own desktop). A stage that stops, a warm card and a step of the last one that fails
//! each leave the text console with their own line and nothing of the later steps; a hang reaches the console's
//! line and gives the flip back to the firmware's picture, with the IH and the thermal taker still on.
//! `ktests_rdna4bootrig` holds the fake card's steps.

use crate::devs::Key;
use crate::hw::boot::BOUND_NS;
use crate::ktests_rdna4bootrig::{Out, Said, Told, chip, done};
use crate::rdna4::cardboot::{self, Fail};
use crate::rdna4::fakefiles::{model, warm};
use crate::rdna4::hang::{ANSWER_LINE, CONSOLE_LINE};
use crate::rdna4::ihhooks::HOOKS;
use crate::rdna4::livestage::Claim;
use crate::rdna4::messfake::Spoil;
use crate::rdna4::stage::Stage;
use alloc::format;
use alloc::string::String;
use drm::file::MinorKind;
use drm::node::open_device;
use ktest::kassert;
use linux::errno::ENODEV;

/// The node's place: renderD139, clear of `drm=fake`'s renderD128.
const PLACE: usize = 11;

/// The whole start: up on its node, the desktop held then told up, each step once and in its order.
#[inline(never)]
fn up() -> ktest::TestResult {
    static SAID: Said = Said::new("ktest.rdna4.boot.up");
    let out = Out::new(Key::new(0, 0xE1, 0, 0), PLACE);
    cardboot::spawn(out.key, PLACE, chip(model(), out)?, BOUND_NS, &SAID)?;
    let a = done(out.key)?;
    let res = up_checks(out, &SAID, &a);
    let stopped = out.stop();
    res?;
    stopped
}
ktest::ktest!("gx.rdna4.boot.up", Safe, up);

#[inline(never)]
fn up_checks(out: &'static Out, said: &'static Said, a: &str) -> ktest::TestResult {
    let minor = 128 + PLACE as u32;
    kassert!(a.starts_with(&format!("boot: PASS: up on renderD{minor}")), "the start: {a}");
    let told = said.all();
    kassert!(matches!(told.as_slice(), [Told::Hold(_), Told::Up]), "what the desktop was told: {told:?}");
    kassert!(out.order() == ["runtime", "watch", "node", "flip", "dal", "idle", "power"], "the steps: {:?}", out.order());
    kassert!(a.contains("up: display's word to the power controller: mode not the trace's (v_total=1481/1653 "), "the step dal on the fake's firmware mode: {a}");
    // The idle step asks the step dal's state (`idleseam::of`): on the firmware's mode it replayed no commit, so no CAB.
    kassert!(a.contains("up: no display idle optimisation: the firmware's mode is not one the step dal could replay"), "the idle step on the step dal's state: {a}");
    kassert!(a.contains("dmub: SCRATCH0 0x00000083 after") && a.contains("boot: the chain stands (23 stages"), "the report: {a}");
    kassert!(a.contains("up: the runtime stands") && a.contains(&format!("up: the node answers on renderD{minor}")) && a.contains("up: the flip stands"), "{a}");
    let names: alloc::vec::Vec<&str> = HOOKS.of(out.key).names().iter().map(|(_, _, n)| *n).collect();
    for want in ["fences", "faults"] {
        kassert!(names.iter().any(|n| n.contains(want)), "no {want} hook under the card's key: {names:?}");
    }
    kassert!(a.contains("boot: IH hooks: "), "the answer names no hook: {a}");
    kassert!(out.slot.minor() == Some(minor), "the node: {:?}", out.slot.minor());
    let half = out.half.get().ok_or("no job half")?;
    kassert!(runs(half), "the job half's thread does not run");
    kassert!(out.pair.get().is_some() && out.installed.load(core::sync::atomic::Ordering::Acquire), "the flip: not attached or not installed");
    kassert!(Claim::take(out.key).is_some(), "the card's stage calls were not given back");
    // A second start of the same card in this boot.
    kassert!(cardboot::spawn(out.key, PLACE, chip(model(), Out::new(out.key, PLACE))?, BOUND_NS, said).is_err(), "a second start in this boot");
    // Georg's hang rule through the steps the start set up: the line on the console once, the picture back on
    // the firmware's, the node refuses a new open, the answer says it; the taker still reads the card.
    let gpu = out.slot.gpu().ok_or("no backend")?;
    let dev = drm::device::by_render_minor(minor).ok_or("no device")?;
    let p = out.pair.get().ok_or("no pair")?;
    p.flip_to(0x00ff_00ff)?;
    kassert!(p.shows(p.a1), "the flip did not reach scanout B: {:x?}", p.shown());
    let bars = out.bars.get().ok_or("no bars")?;
    kassert!(bars.hang.lost(PLACE, "ktest"), "the flag was up before");
    out.shows.wait_shown(1)?;
    kassert!(out.shows.lines() == [String::from(CONSOLE_LINE)] && out.shows.steps() == ["shut", "console", "picture"], "the hang's screen: {:?}, {:?}", out.shows.lines(), out.shows.steps());
    // The order for A0 went out; the display takes it at the next vblank (the fake's time moves only when told).
    p.e.advance(20_000_000);
    kassert!(p.shows(crate::rdna4::fakemodel::MC_BASE), "the hang left scanout B shown: {:x?}", p.shown());
    kassert!(open_device(dev.clone(), MinorKind::Render, false).err() == Some(ENODEV), "a lost card's node opened");
    // The answer's hang line comes from the card's owner (`cardboot::answer`), which the fake has none of; the host
    // test `the_boots_answer_says_how_the_start_went_its_hooks_and_the_hang` holds `Boots::answer` to it.
    kassert!(!cardboot::answer(out.key).contains(ANSWER_LINE), "a hang line without an owner");
    kassert!(!bars.hang.lost(PLACE, "ktest again"), "the flag was raised twice");
    kassert!(out.pm_reads()? > 0 && gpu.open_files() == 0, "the thermal taker does not read the card after the hang");
    Ok(())
}

/// A stage that stops: the console's line for it, nothing of the last step, the IH and the taker on.
#[inline(never)]
fn stopped() -> ktest::TestResult {
    static SAID: Said = Said::new("ktest.rdna4.boot.stopped");
    let out = Out::new(Key::new(0, 0xE2, 0, 0), PLACE);
    let mut c = chip(model(), out)?;
    c.fake.spoil = Some(Spoil { stage: Stage::GcHub, byte: 0x2825 * 4, nth: 1, xor: 0x10 });
    cardboot::spawn(out.key, PLACE, c, BOUND_NS, &SAID)?;
    let a = done(out.key)?;
    kassert!(a.starts_with("boot: FAIL at gchub"), "the start: {a}");
    let told = said_no_gpu(&SAID)?;
    kassert!(told == cardboot::console_line(Fail::Stage(Stage::GcHub)), "the console's line: {told}");
    kassert!(out.order().is_empty() && out.slot.minor().is_none() && out.half.get().is_none(), "a step after the stop: {:?}", out.order());
    kassert!(HOOKS.of(out.key).is_empty(), "hooks registered for a card that stopped");
    kassert!(Claim::take(out.key).is_some(), "the card's stage calls were not given back");
    Ok(())
}
ktest::ktest!("gx.rdna4.boot.stopped", Safe, stopped);

/// A warm card after a Reload (Georg's rule): refused after the one look, nothing written, nothing of the last
/// step, the console's own words; the same for the inherited note that the kernel before sent to the bootloader.
#[inline(never)]
fn warm_card() -> ktest::TestResult {
    static SAID: Said = Said::new("ktest.rdna4.boot.warm");
    static NOTE: Said = Said::new("ktest.rdna4.boot.note");
    for (k, said, spent) in [(0xE3u8, &SAID, false), (0xE4, &NOTE, true)] {
        let out = Out::new(Key::new(0, k, 0, 0), PLACE);
        let mut c = chip(if spent { model() } else { warm() }, out)?;
        if spent {
            c.fake.s.boot_before = Some(rdna4_core::bootnote::BootNote { sent: 3, failed: None });
        }
        let writes = c.fake.m.as_ref().map(|m| m.writes.len());
        cardboot::spawn(out.key, PLACE, c, BOUND_NS, said)?;
        let a = done(out.key)?;
        kassert!(a.starts_with("boot: FAIL at warm"), "spent {spent}: {a}");
        kassert!(said_no_gpu(said)? == cardboot::WARM_LINE, "spent {spent}: {:?}", said.all());
        kassert!(writes == Some(0) && out.order().is_empty(), "spent {spent}: written before {writes:?}, steps {:?}", out.order());
    }
    Ok(())
}
ktest::ktest!("gx.rdna4.boot.warm", Safe, warm_card);

/// A step of the last one that fails: its own line, no node, the job half (if it ran) ended.
#[inline(never)]
fn step_fails() -> ktest::TestResult {
    static NODE: Said = Said::new("ktest.rdna4.boot.node");
    static FLIP: Said = Said::new("ktest.rdna4.boot.flip");
    for (k, said, step, fail) in [(0xE5u8, &NODE, "node", Fail::Node), (0xE6, &FLIP, "flip", Fail::Flip)] {
        let out = Out::new(Key::new(0, k, 0, 0), PLACE);
        out.fail_at(step);
        cardboot::spawn(out.key, PLACE, chip(model(), out)?, BOUND_NS, said)?;
        let a = done(out.key)?;
        kassert!(a.starts_with(&format!("boot: FAIL at {}", fail.word())), "{step}: {a}");
        kassert!(said_no_gpu(said)? == cardboot::console_line(fail), "{step}: {:?}", said.all());
        if step == "node" {
            kassert!(out.slot.minor().is_none() && out.half.get().is_none(), "{step}: a node or a job half stayed");
        }
        let stopped = out.stop();
        stopped?;
    }
    kassert!(cardboot::console_line(Fail::Node) != cardboot::console_line(Fail::Flip), "the two lines are the same");
    Ok(())
}
ktest::ktest!("gx.rdna4.boot.step_fails", Safe, step_fails);

/// The job half's thread goes round by itself (it naps at most `IDLE_NS` between rounds).
fn runs(h: &crate::rdna4::jobhalf::JobHalf<'static>) -> bool {
    let r0 = h.shared.rounds.load(core::sync::atomic::Ordering::Acquire);
    let until = time::now_ns() + 2_000_000_000;
    while time::now_ns() < until {
        if h.shared.rounds.load(core::sync::atomic::Ordering::Acquire) > r0 {
            return true;
        }
        sched::sleep_ns(5_000_000);
    }
    false
}

/// The one line the desktop was told after its hold.
fn said_no_gpu(said: &Said) -> Result<String, String> {
    match said.all().as_slice() {
        [Told::Hold(_), Told::NoGpu(l)] => Ok(l.clone()),
        other => Err(format!("what the desktop was told: {other:?}")),
    }
}

/// JB's 2 s on the fake card (`ktests_rdna4w46::hung`) raises the flag; the hang's thread writes the console's line
/// once and asks for the picture once, nothing more after a second hang.
#[inline(never)]
fn hang_shown() -> ktest::TestResult {
    let j = crate::ktests_rdna4w46card::joined(0xE9)?;
    let out = Out::new(j.r.c.key, 0);
    crate::rdna4::cardhang::watch(&j.r.bars.hang, 0, &out.shows)?;
    let (dev, f) = crate::ktests_rdna4gd::file(&j.r)?;
    let res = crate::ktests_rdna4w46::hung(&j, &dev, &f);
    drop(f);
    drm::device::unregister(&dev);
    res?;
    out.shows.wait_shown(1)?;
    kassert!(!j.r.bars.hang.lost(0, "ktest again"), "the flag was raised twice");
    sched::sleep_ns(50_000_000);
    kassert!(out.shows.lines() == [String::from(CONSOLE_LINE)] && out.shows.steps() == ["shut", "console", "picture"], "the hang's screen: {:?}, {:?}", out.shows.lines(), out.shows.steps());
    core::mem::forget(j.stop());
    Ok(())
}
ktest::ktest!("gx.rdna4.boot.hang_shown", Safe, hang_shown);

/// The card's flip engine given up (the hang's first step): no call goes through any more, the picture back on A0
/// (here without a pair: QEMU has no card, and the switch stays off for the rest of this run, so QemuOnly).
#[inline(never)]
fn flip_off() -> ktest::TestResult {
    use crate::rdna4::flipoff::{ENGINE, give_up};
    use gopfb::fbdev::flip::{FlipError, ScanoutFlip};
    kassert!(crate::rdna4::cardflip::get().is_none(), "a card's pair in QEMU");
    let e = give_up();
    kassert!(e.as_ref().is_err_and(|e| e.contains("does not flip")), "{e:?}");
    kassert!(!ENGINE.ready() && !ENGINE.active() && ENGINE.shown().is_none() && ENGINE.vblank().is_none(), "the engine still answers");
    kassert!(matches!(ENGINE.begin(&[0; 4], 2), Err(FlipError::Off)) && ENGINE.direct_flip(1) == Err(FlipError::Off) && ENGINE.direct_buffer(1).is_none(), "a call went through");
    kassert!(ENGINE.present_shown(&[0; 4], 2, (0, 0, 2, 2)).is_err(), "a present went through");
    Ok(())
}
ktest::ktest!("gx.rdna4.boot.flip_off", QemuOnly, flip_off);

/// The whole start with its last step on the ktest's own thread, so the release run's stack budget (48 KiB) measures
/// what the boot's thread `gpu-card-boot` needs for it; the stages' own depth stays within their budget.
#[inline(never)]
fn on_this_stack() -> ktest::TestResult {
    let out = Out::new(Key::new(0, 0xE7, 0, 0), PLACE + 1);
    let mut c = alloc::boxed::Box::new(chip(model(), out)?);
    let r = cardboot::run(&mut *c, time::now_ns() + BOUND_NS);
    let stopped = out.stop();
    kassert!(r.outcome == cardboot::Outcome::Up(128 + PLACE as u32 + 1), "the start: {:?}\n{}", r.outcome, r.lines.join("\n"));
    kassert!(r.deepest > 0 && r.deepest <= crate::rdna4::fakemodel::STAGE_STACK, "a stage reached the card {} bytes below the start", r.deepest);
    stopped
}
ktest::ktest!("gx.rdna4.boot.stack", Safe, on_this_stack);

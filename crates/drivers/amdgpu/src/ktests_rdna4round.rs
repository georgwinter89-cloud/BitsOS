//! Wave 47 (RD), in the kernel: the first desktop round's pieces on the fake card. `views`: the start at boot on the
//! fake (`cardboot::run` on `FakeChip`) and every view over it, the protocol in the measurement's form with the
//! display after exactly `pmfw` and `dmub`. `picture`: the test picture on the fake pair, A0 -> B
//! -> A0 landed, B holding the pattern, the console's picture back, the lock never left set. `copycheck`: the check
//! over GD's backend and JB's job half on the fake card (`ktests_rdna4w46card::joined`): every other register refused
//! before anything is read; the fake copy engine stops at the program's register write as row
//! `job-sdma-priv-hang` assumes, so Linux's 2 s timeout makes it a hang of the card, the register unchanged, and the
//! programs' copy jobs still refused. `no_card`: the tools answer plainly and touch nothing without the card.

use crate::devs::{Family, Key};
use crate::ktests_rdna4w46card::joined;
use crate::rdna4::bootrec::BETWEEN;
use crate::rdna4::cardboot::{self, Boots, Chip, Outcome};
use crate::rdna4::cardbootfake::{Clock, FakeChip};
use crate::rdna4::cardpicture;
use crate::rdna4::copycheck::{self, Outcome as Check, Probe};
use crate::rdna4::copychecklive::LiveProbe;
use crate::rdna4::fakefiles::model;
use crate::rdna4::fakeflippair::{self as fp, W};
use crate::rdna4::ihhooks::HOOKS;
use crate::rdna4::jobhalf::Round;
use crate::rdna4::messfake::Fake;
use crate::rdna4::roundview::{self, FlipLines, RoundFacts, VIEWS};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use drm::gpu::GpuDevice;
use drm::uapi::AMDGPU_HW_IP_DMA;
use ktest::kassert;

/// The stage calls are held under a key no device of a QEMU boot has.
const HELD: Key = Key::new(0, 0x7e, 0, 0);

#[inline(never)]
pub(crate) fn views() -> ktest::TestResult {
    let fake = Fake::new(crate::ktests_devs::card_facts(Key::new(0, 4, 0, 0)), model()).ok_or("the measured card did not attach")?;
    let mut c = Box::new(FakeChip::new(Box::new(fake)));
    (c.key, c.clock) = (HELD, Clock::Kernel);
    let r = cardboot::run(&mut *c, time::now_ns() + crate::hw::boot::BOUND_NS);
    kassert!(r.outcome == Outcome::Up(crate::rdna4::cardbootfake::KEPT), "the start stopped: {:?}", r.outcome);
    let boots = Boots::new("ktest.rdna4.round.boots");
    boots.begin(HELD)?;
    boots.end(HELD, r.clone());
    let none = String::from(crate::rdna4::roundlive::NO_NODE);
    let pair = fp::pair(|_, _| {})?;
    let f = Box::new(RoundFacts {
        card: String::from("card0"),
        boot: Some(r),
        answer: boots.answer(HELD, &HOOKS.of(HELD), None),
        hung: false,
        thermal: Ok(Vec::new()),
        jobs: Err(none.clone()),
        node: Err(none),
        flip: FlipLines { holder: "no flip engine holds gopfb's slot", state: Ok(cardpicture::state_lines(&pair.s)) },
        display_now: Ok(c.look()),
    });
    for v in &VIEWS {
        let text = roundview::answer(&f, v.name, None)?;
        kassert!(text.starts_with(&format!("round {} on card0: ", v.name)) && text.lines().nth(1).is_some_and(|l| l.starts_with("rows: ")), "{}: {text}", v.name);
    }
    let p = roundview::answer(&f, "protocol", None)?;
    kassert!(p.matches("\nSTART ").count() == 23 && p.matches("\nWEITER ").count() == 23 && p.contains("\nENDE nach=late "), "the protocol's stages");
    for st in BETWEEN {
        kassert!(p.contains(&format!("\nBLICK display nach={} writes=0 us=0\n", st.name())), "no look after {}", st.name());
    }
    kassert!(p.matches(" writes=0 us=0\n").count() == BETWEEN.len() + 2, "looks other than before, after pmfw and dmub, and after");
    Ok(())
}
ktest::ktest!("gx.rdna4.round.views", Safe, views);

#[inline(never)]
pub(crate) fn picture() -> ktest::TestResult {
    let p = Box::new(fp::pair(|_, _| {})?);
    let base: Vec<u32> = (0..W * fp::H).map(|i| 0x0020_3040 ^ i).collect();
    let pat = cardpicture::pattern(W, fp::H)?;
    let r = cardpicture::show(&p.s, &base, &pat, &|| {}, &|| Some(()));
    kassert!(r.landed && r.back && r.failed == 0, "{:?}", r.lines);
    kassert!(p.shows(crate::rdna4::fakemodel::MC_BASE) && !p.e.locked() && p.s.regs().refused() == 0, "A0 at the end, the lock released, nothing refused");
    let mut a0 = alloc::vec![0u32; base.len()];
    kassert!(p.s.read_window(0, (0, 0, W, fp::H), &mut a0) && a0 == base, "the console's picture back on A0");
    Ok(())
}
ktest::ktest!("gx.rdna4.round.picture", Safe, picture);

#[inline(never)]
pub(crate) fn copy_check() -> ktest::TestResult {
    let j = joined(0xD7)?;
    let disc = &j.r.c.fake.att.discovery;
    let writes = j.model(|m| m.writes.len())?;
    for name in ["SCRATCH_REG0", "SDMA0_PUB_DUMMY_REG0", "MP1_SMN_C2PMSG_66", "GRBM_SCRATCH_REG6"] {
        kassert!(copycheck::aim(name, disc).is_err(), "{name} was not refused");
    }
    kassert!(j.model(|m| m.writes.len())? == writes, "a refused aim wrote to the card");
    let t = copycheck::aim("GRBM_SCRATCH_REG7", disc)?;
    // On the fake the job half runs no thread: its rounds and the model's clock stand in for the card's 2 s.
    let wait = |f: &alloc::sync::Arc<drm::fence::Fence>| {
        for _ in 0..8 {
            if drm::fence::is_signaled(f) || j.half.round() == Round::Exit {
                break;
            }
            if j.model(|m| crate::gpucore::psp::Hw::delay_us(m, 500_000)).is_err() {
                break;
            }
        }
        drm::fence::is_signaled(f)
    };
    // An IB longer than its one page is refused before any page, VM or job.
    let long = alloc::vec![0u32; 1025];
    let no = LiveProbe { gpu: &j.r.gpu, wait: &wait }.run(&long);
    kassert!(no.as_ref().is_err_and(|e| e.contains("does not fit its page")) && j.model(|m| m.writes.len())? == writes, "the long IB: {:?}", no.map(|_| ()));
    let (o, lines) = copycheck::check(&mut LiveProbe { gpu: &j.r.gpu, wait: &wait }, t);
    kassert!(o == Check::Stopped, "the fake copy engine stops at the program's register write: {o:?}\n{}", lines.join("\n"));
    kassert!(j.r.bars.hang.is_lost(), "no hang after the copy engine stopped");
    let halt = j.model(|m| m.sdma.e[0].halted.clone())?;
    // The model reports the client IB's register write as one it never hands to its bus (`sim::Engine::run_client_ibs`).
    let at = format!("a register write to dword {:#x}", t.byte() / 4);
    kassert!(halt.as_deref().is_some_and(|h| h.contains(&at)), "SDMA0 stopped elsewhere than at the check's write: {halt:?}");
    let rest = j.model(|m| m.writes[writes..].iter().filter(|w| w.0 == t.byte()).count())?;
    kassert!(rest == 0, "the check wrote the register {rest} times");
    kassert!(!crate::rdna4::cardinfo::PROGRAM_COPY_JOBS && j.r.gpu.rings_ready(AMDGPU_HW_IP_DMA) == 0, "a DMA ring for programs after the check");
    let held = j.stop();
    // Held until the restart, as on the card.
    core::mem::forget(held);
    Ok(())
}
ktest::ktest!("gx.rdna4.round.copycheck", Safe, copy_check);

/// Without an RX 9070 XT (QEMU, the Mini-PC) each tool answers one plain line; with one, the check refuses without
/// its confirmation and the picture's state reads only.
pub(crate) fn no_card() -> ktest::TestResult {
    let card = crate::devs::registry().all().iter().any(|d| d.family == Family::Rdna4);
    let check = crate::tools_round::copy_check(None);
    if !card {
        kassert!(crate::rdna4::roundlive::card(None).is_err_and(|e| e.starts_with("no RX 9070 XT here")), "a card found");
        kassert!(crate::tools_round::picture(true, 0).is_err_and(|e| e.starts_with("no RX 9070 XT here")), "the picture without a card");
        kassert!(crate::tools_round::copy_check(Some("GRBM_SCRATCH_REG7")).is_err_and(|e| e.starts_with("no RX 9070 XT here")), "the check without a card");
    }
    kassert!(check.as_ref().is_err_and(|e| e.starts_with("no RX 9070 XT here") || e.starts_with("confirm must name")), "the check without confirm: {check:?}");
    Ok(())
}
ktest::ktest!("gx.rdna4.round.no_card", Safe, no_card);

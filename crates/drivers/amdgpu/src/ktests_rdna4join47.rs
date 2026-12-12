//! Wave 47 (IN), in the kernel: the joins of the wave's items on the fake card brought up by the boot's own start
//! (`cardboot::spawn` with `cardup::run` as its last step over `ktests_rdna4bootrig`'s steps). `round`: RD's round
//! views over BW's wired card (the start's report with its last step in the protocol, the node and the job half
//! behind it, the flip pair) and RD's test picture on the boot's pair; after a hang the views read nothing of the
//! card. `timeout`: a job that never ends, on the job half's own thread, reaches Linux's 2 s timeout, the owner's hang
//! flag, the hang's thread and the console's line, with the picture given back. MS's join is `ktests_rdna4ms`.

use crate::devs::Key;
use crate::hw::boot::BOUND_NS;
use crate::ktests_hw::KMem;
use crate::ktests_hw_jobs::job;
use crate::ktests_rdna4bootrig::{Out, Said, chip, done};
use crate::ktests_rdna4jobrig::{Ctx, status, stuck_ib};
use crate::ktests_rdna4w46::{card_vm, window};
use crate::rdna4::bootrec::BETWEEN;
use crate::rdna4::cardboot::{self, Outcome};
use crate::rdna4::fakefiles::model;
use crate::rdna4::hang::CONSOLE_LINE;
use crate::rdna4::roundlive::{self, HUNG};
use crate::rdna4::roundview::{self, RoundFacts, VIEWS};
use crate::rdna4::{cardflip, cardpicture};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use drm::file::MinorKind;
use drm::gpu::GpuDevice;
use drm::job::{SchedPriority, Submission};
use drm::node::open_device;
use drm::uapi::AMDGPU_HW_IP_GFX;
use ktest::kassert;
use linux::errno::{ENODEV, ETIME};

/// renderD141 and renderD142: clear of `drm=fake`'s renderD128 and of the other boot tests' places.
const PLACE: usize = 13;

/// The fake card up through the boot's own start, its answer PASS on renderD<128 + place>.
fn booted(k: u8, place: usize, said: &'static Said) -> Result<&'static Out, String> {
    let out = Out::new(Key::new(0, k, 0, 0), place);
    cardboot::spawn(out.key, place, chip(model(), out)?, BOUND_NS, said)?;
    let a = done(out.key)?;
    kassert!(a.starts_with(&format!("boot: PASS: up on renderD{}", 128 + place)), "the boot's start: {a}");
    Ok(out)
}

/// The fake card's reads for the views: its thermal taker's count, the boot's flip pair; the fake display's look
/// now is the model's, which the runtime holds.
struct Fake(&'static Out);

impl roundlive::Reads for Fake {
    fn thermal(&self) -> Result<Vec<String>, String> {
        self.0.pm_reads().map(|n| alloc::vec![format!("thermal: the fake's taker, {n} reads")])
    }
    fn flip_state(&self) -> Result<Vec<String>, String> {
        Ok(cardpicture::state_lines(&self.0.pair.get().ok_or("no flip pair")?.s))
    }
    fn display_now(&self) -> Result<Vec<String>, String> {
        Err(String::from("the fake display is the model's, which the runtime holds"))
    }
}

/// The views' facts through `roundlive::assemble`, the card's own assembly, from the boot's parts: the kept report
/// and answer under the card's key, the node's backend, the hang flag, the fake's reads.
fn facts_of(out: &'static Out) -> Result<Box<RoundFacts>, String> {
    let bars = out.bars.get().ok_or("no runtime")?;
    let kept = roundlive::Kept { card: String::from("card0"), boot: cardboot::report(out.key), answer: cardboot::answer(out.key), hung: bars.hang.is_lost(), holder: cardflip::holder() };
    Ok(Box::new(roundlive::assemble(kept, out.slot.gpu().zip(out.slot.minor()), &Fake(out))))
}

#[inline(never)]
fn round() -> ktest::TestResult {
    static SAID: Said = Said::new("ktest.rdna4.join47.round");
    let out = booted(0xED, PLACE, &SAID)?;
    let res = round_checks(out);
    let stopped = out.stop();
    res?;
    stopped
}
ktest::ktest!("gx.rdna4.join47.round", Safe, round);

#[inline(never)]
fn round_checks(out: &'static Out) -> ktest::TestResult {
    let minor = 128 + PLACE as u32;
    let r = cardboot::report(out.key).ok_or("the boot kept no report")?;
    kassert!(r.outcome == Outcome::Up(minor), "the kept report: {:?}", r.outcome);
    let f = facts_of(out)?;
    for v in &VIEWS {
        let text = roundview::answer(&f, v.name, None)?;
        kassert!(text.starts_with(&format!("round {} on card0: ", v.name)) && text.lines().nth(1).is_some_and(|l| l.starts_with("rows: ")), "{}: {text}", v.name);
    }
    let start = roundview::answer(&f, "start", None)?;
    kassert!(start.contains(&format!("\nstart: up on renderD{minor}, 23 stages asked, ")), "{start}");
    let p = roundview::answer(&f, "protocol", None)?;
    kassert!(p.matches("\nSTART ").count() == 23 && p.matches("\nWEITER ").count() == 23, "the protocol's stages");
    for st in BETWEEN {
        kassert!(p.contains(&format!("\nBLICK display nach={} writes=0 us=0\n", st.name())), "no look after {}", st.name());
    }
    // The last step in the protocol, in Linux's order, before its end line.
    let ups: Vec<&str> = p.lines().filter_map(|l| l.strip_prefix("OBEN up: ")).collect();
    // Wave 58: the step dal after the flip, then the idle step on its state (`idleseam::of`: on the firmware's mode no
    // replayed commit, so no CAB), then the power.
    kassert!(ups.len() == 6 && ups[5].starts_with("the fake card's gfxoff: ") && ups[4].starts_with("no display idle optimisation: the firmware's mode is not one the step dal could replay") && ups[3].starts_with("display's word to the power controller: ") && ups[0].starts_with("the runtime stands") && ups[1] == format!("the node answers on renderD{minor}") && ups[2].starts_with("the flip stands"), "the last step in the protocol: {ups:?}");
    kassert!(p.lines().any(|l| l.starts_with("OBEN rung job-")), "the job rungs are not in the protocol");
    kassert!(p.find("\nOBEN ").zip(p.find("\nENDE ")).is_some_and(|(a, b)| a < b), "the last step after the end line");
    let node = roundview::answer(&f, "node", None)?;
    kassert!(node.contains(&format!("\nnode: renderD{minor}\n")) && node.contains("\nnode: backend: "), "{node}");
    let jobs = roundview::answer(&f, "jobs", None)?;
    kassert!(jobs.contains("jobs gfx_0.0.0: wptr ") && jobs.contains("jobs: 0 queued, 0 held, 0 faults"), "{jobs}");
    // QEMU's gopfb slot stays empty (the fake card shows no firmware picture); the pair's own state reads.
    let flip = roundview::answer(&f, "flip", None)?;
    kassert!(flip.contains("\nslot: no flip engine holds gopfb's slot\n") && flip.contains("vblank: frame "), "{flip}");
    picture(out)?;
    // After a hang the views read nothing of the card, and the picture's state refuses.
    let bars = out.bars.get().ok_or("no runtime")?;
    kassert!(bars.hang.lost(PLACE, "ktest"), "the flag was up before");
    out.shows.wait_shown(1)?;
    let f = facts_of(out)?;
    kassert!(f.flip.state.as_ref().is_err_and(|e| e == HUNG) && f.thermal.as_ref().is_err_and(|e| e == HUNG), "a hung card's flip or thermal read");
    let start = roundview::answer(&f, "start", None)?;
    kassert!(start.contains("\nstart: the card hung since: yes\n"), "{start}");
    Ok(())
}

/// RD's test picture on the boot's own flip pair: B shown whole, read back, A0 again.
fn picture(out: &'static Out) -> ktest::TestResult {
    let p = out.pair.get().ok_or("no flip pair")?;
    let (w, h) = p.s.size();
    let base: Vec<u32> = (0..w * h).map(|i| 0x0010_2030 ^ i).collect();
    let pat = cardpicture::pattern(w, h)?;
    let shown = cardpicture::show(&p.s, &base, &pat, &|| {}, &|| Some(()));
    kassert!(shown.landed && shown.back && shown.failed == 0, "{:?}", shown.lines);
    kassert!(p.shows(crate::rdna4::fakemodel::MC_BASE) && !p.e.locked(), "A0 at the end, the lock released");
    Ok(())
}

#[inline(never)]
fn timeout() -> ktest::TestResult {
    static SAID: Said = Said::new("ktest.rdna4.join47.timeout");
    let out = booted(0xEE, PLACE + 1, &SAID)?;
    let res = timeout_checks(out);
    let stopped = out.stop();
    res?;
    stopped
}
ktest::ktest!("gx.rdna4.join47.timeout", Safe, timeout);

#[inline(never)]
fn timeout_checks(out: &'static Out) -> ktest::TestResult {
    let minor = 128 + PLACE as u32 + 1;
    let dev = drm::device::by_render_minor(minor).ok_or("no device")?;
    let f = open_device(dev.clone(), MinorKind::Render, false).map_err(|e| format!("open: errno {e}"))?;
    let m = KMem::new();
    let w = window(&f, &m)?;
    let vm = card_vm(&f)?;
    let ctx = Ctx::new();
    let (jb, ends) = job(ctx.entity(AMDGPU_HW_IP_GFX, SchedPriority::Normal), alloc::vec![w.ib(0, &stuck_ib(0))?]);
    let g = out.slot.gpu().ok_or("no backend")?;
    g.submit(Submission { jobs: alloc::vec![jb], vm, deps: Vec::new(), user_fence: None, bos: Vec::new(), generation: 0 }).map_err(|e| format!("submit: errno {e}"))?;
    g.kick();
    let bars = out.bars.get().ok_or("no runtime")?;
    // The job thread runs its rounds by itself; the 2 s are the model's clock, which moves only when told.
    let wait = |ms: u64| sched::sleep_ns(ms * 1_000_000);
    wait(50);
    bars.lend(|m| crate::gpucore::psp::Hw::delay_us(m, 1_999_000))?;
    wait(200);
    kassert!(!bars.hang.is_lost() && out.shows.steps().is_empty(), "called hung before 2 s: {}", out.half.get().map(|h| h.describe().join("; ")).unwrap_or_default());
    bars.lend(|m| crate::gpucore::psp::Hw::delay_us(m, 2_000))?;
    out.shows.wait_shown(1)?;
    kassert!(out.shows.lines() == [String::from(CONSOLE_LINE)] && out.shows.steps() == ["shut", "console", "picture"], "the hang's screen: {:?}, {:?}", out.shows.lines(), out.shows.steps());
    // The job half flags the card lost (which wakes the hang's thread) before it ends the jobs (`JobRound::give_up`),
    // so the screen can stand before the end: wait for the end, as long as the screen may take.
    let until = time::now_ns() + 5_000_000_000;
    while status(&ends) == 0 && time::now_ns() < until {
        sched::sleep_ns(1_000_000);
    }
    kassert!(status(&ends) == -(ETIME as i32), "the stuck job's end: {}", status(&ends));
    kassert!(open_device(dev, MinorKind::Render, false).err() == Some(ENODEV), "a lost card's node opened");
    drop(f);
    Ok(())
}

//! Wave 46 (DF): the fake card's flip as the host tests and the ktests build it. `fixture` is the engine as kwin's
//! flip (`linuxseq/dcn/flip.txt`) finds the card, `fixture_log` what the fixture says one flip does; `pair` is the
//! scanout pair over the take-over's fake display (`fakedcn`, one HUBP as the firmware lit it, or two of an ODM split
//! with `fakeflip::odm_two`), with A0 at the picture and A1 at scanout B where `gmc` puts it. The frames are a
//! 64 x 32 corner of the 2560-pixel-wide picture, so the windows stay small (the plan judges the whole picture).

use super::dcnflipmap::FlipMap;
use super::dcnlit::Ctx;
use super::dcnmap::DcnMap;
use super::dcnscan::{self, CardScanout, Picture, Plan, VramFb};
use super::fakecard::FakeCard;
use super::fakedcn::FakeDcn;
use super::fakeflip::{Access, EngineClock, FlipEngine, RamVram, flip_lines, flip_writes, hubp_of};
use super::fakemodel::MC_BASE;
use super::vramheap::SCANOUT_B;
use crate::gpucore::disc::{Discovery, parse};
use crate::ktests_rdna4heap::{BAR0, VRAM, after_gmc, layout};
use crate::scanout::Timing;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;
use gopfb::{GopFb, Layout};

/// The address kwin flipped to, and the one shown before (the in-use address the fixture reads).
pub const TO: u64 = 0x83_de00_0000;
pub const FROM: u64 = 0x83_f000_0000;
pub const W: u32 = 64;
pub const H: u32 = 32;
pub const STRIDE: u32 = 2560;
pub const LEN: u64 = STRIDE as u64 * H as u64 * 4;
/// The GOP's picture as the fake card has it (VRAM offset 0, `fakedcn`'s assumed surface).
pub const PICTURE: Picture = Picture { mc: MC_BASE, width: 2560, height: 1440, stride: STRIDE };

pub fn disc() -> Result<Discovery, String> {
    parse(&FakeCard::measured().blob).map_err(|e| format!("the measured blob: {e:?}"))
}

pub fn dcn_map(disc: &Discovery) -> Result<DcnMap, String> {
    DcnMap::from_disc(disc).ok_or_else(|| String::from("the measured table has no display"))
}

/// The firmware mode's timing as the take-over's fake assumes it (row `display-rate`): `Timing::new(2720, 1481,
/// 241_500_000, 1478)`.
pub const TIMING: Timing = Timing { line_ps: 2720 * 1_000_000_000_000 / 241_500_000, v_total: 1481, vblank_start: 1478 };

/// The engine as flip.txt finds the card: each register whose first access in the fixture is a read holds that
/// value (the engine puts the lock and pending bits in by its own state), both HUBPs asked for and show `FROM`.
pub fn fixture(map: FlipMap, hubps: [bool; 4]) -> Arc<FlipEngine> {
    let mut regs = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for l in flip_lines() {
        if seen.insert(l.byte) && !l.write {
            regs.insert(l.byte, l.value);
        }
    }
    for h in &map.hubp[..2] {
        regs.insert(h.addr_high, (FROM >> 32) as u32);
        regs.insert(h.addr, FROM as u32);
        regs.insert(h.inuse, FROM as u32);
        regs.insert(h.inuse_high, (FROM >> 32) as u32);
    }
    FlipEngine::new(regs, map, 0, hubps, flip_writes(hubps), TIMING)
}

/// The fixture's accesses as the engine logs them, for the HUBPs `hubps`.
pub fn fixture_log(hubps: [bool; 4]) -> Vec<Access> {
    flip_lines()
        .filter(|l| hubp_of(l.name).is_none_or(|p| hubps[p]))
        .map(|l| if l.write { Access::W(l.byte, l.value) } else { Access::R(l.byte, l.value) })
        .collect()
}

/// Scanout B where `gmc` puts it, as VRAM offsets.
pub fn scanout_b() -> Result<Range<u64>, String> {
    let l = layout()?;
    Ok(after_gmc(&l, false)?.named(SCANOUT_B).ok_or("no scanout B")?.1.range.clone())
}

pub fn mc(r: &Range<u64>) -> Range<u64> {
    MC_BASE + r.start..MC_BASE + r.end
}

/// The plan on the fake display after `tweak` (and the display it read).
pub fn plan_with(tweak: impl FnOnce(&mut FakeDcn, &DcnMap), picture: Picture, a1: Range<u64>) -> Result<(Result<Plan, String>, FakeDcn), String> {
    plan_in(tweak, Ctx { vram_bytes: VRAM, mc_base: Some(MC_BASE), gop: Some((0, picture.bytes())) }, picture, a1)
}

/// The same with what the boot knows of VRAM and the GOP (`ctx`) given.
pub fn plan_in(tweak: impl FnOnce(&mut FakeDcn, &DcnMap), ctx: Ctx, picture: Picture, a1: Range<u64>) -> Result<(Result<Plan, String>, FakeDcn), String> {
    let disc = disc()?;
    let map = dcn_map(&disc)?;
    let mut dcn = FakeDcn::measured(&disc);
    tweak(&mut dcn, &map);
    let lit = alloc::boxed::Box::new(super::dcntake::take(&mut |b: u32| Some(dcn.read(b).unwrap_or(0)), &map, ctx));
    Ok((dcnscan::plan(&lit, &map, picture, a1), dcn))
}

/// The pair, its engine and its two windows.
pub struct Pair {
    pub e: Arc<FlipEngine>,
    pub s: CardScanout<Arc<FlipEngine>, EngineClock>,
    pub vram: [Arc<RamVram>; 2],
    pub a1: u64,
    pub hubps: Vec<usize>,
    pub map: FlipMap,
}

pub fn pair(tweak: impl FnOnce(&mut FakeDcn, &DcnMap)) -> Result<Pair, String> {
    let b = scanout_b()?;
    let (plan, dcn) = plan_with(tweak, PICTURE, mc(&b))?;
    let plan = plan?;
    let hubps: Vec<usize> = plan.found.pipes.iter().map(|p| usize::from(p.hubp)).collect();
    let lit = core::array::from_fn(|p| hubps.contains(&p));
    let map = plan.seq.map;
    let e = FlipEngine::new(dcn.regs.clone(), map, 0, lit, flip_writes(lit), plan.timing);
    let vram = [Arc::new(RamVram::new(LEN as usize, BAR0.phys)), Arc::new(RamVram::new(LEN as usize, BAR0.phys + b.start))];
    let buf = |v: &Arc<RamVram>, via| GopFb::new(Arc::new(VramFb { vram: v.clone(), start: 0, len: LEN }), W, H, STRIDE, Layout::Bgrx, via).map_err(|e| format!("{via}: {e:?}"));
    let bufs = [buf(&vram[0], "a0")?, buf(&vram[1], "a1")?];
    let a1 = plan.found.a1;
    let s = plan.scanout(e.clone(), EngineClock(e.clone()), bufs)?;
    Ok(Pair { e, s, vram, a1, hubps, map })
}

impl Pair {
    /// Where each lit HUBP scans now (the in-use address) and whether a flip is pending on it.
    pub fn shown(&self) -> Vec<(u64, bool)> {
        self.hubps
            .iter()
            .map(|&p| {
                let h = self.map.hubp[p];
                (u64::from(self.e.reg(h.inuse_high) & 0xFFFF) << 32 | u64::from(self.e.reg(h.inuse)), self.e.pending(p))
            })
            .collect()
    }

    /// Every lit HUBP scans `addr` with nothing pending.
    pub fn shows(&self, addr: u64) -> bool {
        self.shown().iter().all(|s| *s == (addr, false))
    }

    /// A frame of `v` into the hidden buffer, flipped and landed.
    pub fn flip_to(&self, v: u32) -> Result<u64, String> {
        let src = alloc::vec![v; (W * H) as usize];
        let b = self.s.begin(&src, W).map_err(|e| format!("begin: {e:?}"))?;
        devmodel::display::DisplayDevice::present(b, &src, W, (0, 0, W, H)).map_err(|e| format!("present: {e:?}"))?;
        let seq = self.s.commit().map_err(|e| format!("commit: {e:?}"))?;
        self.s.wait(seq).map_err(|e| format!("wait: {e:?}"))?;
        Ok(seq)
    }
}

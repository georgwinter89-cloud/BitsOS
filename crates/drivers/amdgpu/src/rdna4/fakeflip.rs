//! Wave 46 (DF): the fake card's display engine for the flip, a DCN 4.0.1 model that takes nothing but the flip's
//! writes. Its register file starts as the take-over's fake (`fakedcn::FakeDcn::measured`: the trace's reads and the
//! declared assumptions); it logs every access, to be held against kwin's flip (`linuxseq/dcn/flip.txt`), and its
//! own list of what may be written is flip.txt's W lines on the lit pipes, read from the fixture itself (not the
//! flip's `dcnflipmap::Lists`): a write elsewhere is refused and kept in `refused`.
//!
//! What it models (`hubp2_is_flip_pending` and the OTG as the trace shows them): the OTG's lock with its status, in
//! the OTG (UPDATE_LOCK_STATUS) and in each lit HUBP's FLIP_CONTROL (HUBPREQ_MASTER_UPDATE_LOCK_STATUS); an address
//! write that sets PENDING; the flip taken at each vblank start the clock crosses with the OTG unlocked (PENDING
//! clear, the in-use address the requested one, its VMID bits the engine's); the 24-bit frame counter and the line
//! from the clock. The manual trigger is counted and changes nothing: at the firmware's fixed refresh the flip is
//! taken at VUPDATE whether it came or not (row `flip-trigger`), so only the access log proves it is sent. Knobs: a
//! latch that never takes a flip (`stuck`), a register that refuses its writes, or one value of it (`refuse`,
//! `refuse_value`), a lock whose status sets only after some reads of it or never (`grant_after`), and a latch that
//! clears PENDING without moving the in-use address (`drop_pending`). The CRC's registers answer what the file holds:
//! it is never switched on here. The 780M's engine (`tests::flip`) is the model of this one.

use super::dcnflipmap::FlipMap;
use super::depth::stack_at;
use super::runhw::RegIo;
use super::vramio::Vram;
use crate::scanout::{Clock, Timing};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use dcn401_regs::dcn_4_1_0::f;
use ksync::SpinLock;

/// kwin's steady-state flip (in the kernel too: the fake card's ktests hold the engine to it).
pub const FLIP: &str = include_str!("linuxseq/dcn/flip.txt");

/// A line of `FLIP` that is no comment: `load:<n> R|W NAME 0x<dword> 0x<value>` (`dcnfix`).
pub use super::dcnfix::Line;

pub fn flip_lines() -> impl Iterator<Item = Line<'static>> {
    super::dcnfix::lines(FLIP).filter_map(super::dcnfix::rw)
}

/// The HUBP a line of `FLIP` names (`HUBPREQ<n>_`), None for an OTG's.
pub fn hubp_of(name: &str) -> Option<usize> {
    name.strip_prefix("HUBPREQ").and_then(|r| r.chars().next()).and_then(|c| c.to_digit(10)).map(|d| d as usize)
}

/// The bytes `FLIP` writes on OTG0 and the HUBPs `hubps` (it names OTG0, HUBPREQ0 and HUBPREQ1).
pub fn flip_writes(hubps: [bool; 4]) -> BTreeSet<u32> {
    flip_lines().filter(|l| l.write && hubp_of(l.name).is_none_or(|p| hubps[p])).map(|l| l.byte).collect()
}

/// One access as the engine saw it: (byte, value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    R(u32, u32),
    W(u32, u32),
}

struct St {
    regs: BTreeMap<u32, u32>,
    log: Vec<Access>,
    refused: Vec<(u32, u32)>,
    writable: BTreeSet<u32>,
    requested: [u64; 4],
    pending: [bool; 4],
    triggers: u32,
    now: u64,
    frame: u64,
    stuck: bool,
    refuse: Option<u32>,
    refuse_value: Option<(u32, u32)>,
    /// UPDATE_LOCK_STATUS sets at the read after this many reads of the lock since its write; None: never.
    grant_after: Option<u32>,
    lock_reads: u32,
    /// The lowest stack address an access came from (`depth::stack_at`).
    deepest: usize,
    lit: [bool; 4],
    otg: usize,
    map: FlipMap,
    timing: Timing,
    /// Wave 58: the fake DMUB's CAB state (`fakedmubring`): no flip write while it is allowed.
    cab: Option<Arc<AtomicBool>>,
}

pub struct FlipEngine(SpinLock<St>);

fn hi_of(v: u32) -> u64 {
    u64::from(f::HUBPREQ0_DCSURF_PRIMARY_SURFACE_ADDRESS_HIGH__PRIMARY_SURFACE_ADDRESS_HIGH.get(v)) << 32
}

impl FlipEngine {
    /// The engine over `regs` (BAR5 byte -> value) for OTG `otg` with the HUBPs `lit`, taking only `writable`.
    pub fn new(regs: BTreeMap<u32, u32>, map: FlipMap, otg: usize, lit: [bool; 4], writable: BTreeSet<u32>, timing: Timing) -> Arc<FlipEngine> {
        let mut regs = regs;
        let mut requested = [0; 4];
        for (p, r) in requested.iter_mut().enumerate() {
            let h = map.hubp[p];
            let (hi, lo) = (regs.get(&h.addr_high).copied().unwrap_or(0), regs.get(&h.addr).copied().unwrap_or(0));
            *r = hi_of(hi) | u64::from(lo);
            regs.entry(h.inuse).or_insert(lo);
            regs.entry(h.inuse_high).or_insert(hi & 0xFFFF);
        }
        let st = St {
            regs,
            log: Vec::new(),
            refused: Vec::new(),
            writable,
            requested,
            pending: [false; 4],
            triggers: 0,
            now: 60 * timing.period_ns(),
            frame: 0,
            stuck: false,
            refuse: None,
            refuse_value: None,
            grant_after: Some(0),
            lock_reads: 0,
            deepest: usize::MAX,
            lit,
            otg,
            map,
            timing,
            cab: None,
        };
        Arc::new(FlipEngine(SpinLock::named("amdgpu.rdna4.fakeflip", st)))
    }

    fn st(&self) -> ksync::SpinLockGuard<'_, St> {
        self.0.lock()
    }

    // Copies out and single changes: a test never holds the engine's lock across another call of it.
    pub fn log(&self) -> Vec<Access> {
        self.st().log.clone()
    }
    pub fn refused(&self) -> Vec<(u32, u32)> {
        self.st().refused.clone()
    }
    pub fn triggers(&self) -> u32 {
        self.st().triggers
    }
    pub fn now(&self) -> u64 {
        self.st().now
    }
    pub fn deepest(&self) -> usize {
        self.st().deepest
    }
    /// The register as the file holds it (no access logged).
    pub fn reg(&self, b: u32) -> u32 {
        self.st().regs.get(&b).copied().unwrap_or(0)
    }
    pub fn set(&self, b: u32, v: u32) {
        self.st().regs.insert(b, v);
    }
    pub fn pending(&self, p: usize) -> bool {
        self.st().pending[p & 3]
    }
    pub fn locked(&self) -> bool {
        self.st().locked()
    }
    pub fn set_stuck(&self, on: bool) {
        self.st().stuck = on;
    }
    pub fn set_refuse(&self, b: Option<u32>) {
        self.st().refuse = b;
    }
    /// Refuses the write of `v` to `b` alone (the unlock but not the lock, say).
    pub fn set_refuse_value(&self, bv: Option<(u32, u32)>) {
        self.st().refuse_value = bv;
    }
    pub fn set_grant_after(&self, reads: Option<u32>) {
        self.st().grant_after = reads;
    }
    /// Wave 58: refuse every write while the fake DMUB's CAB is allowed (Linux disallows idle before a commit).
    pub fn watch_cab(&self, cab: Arc<AtomicBool>) {
        self.st().cab = Some(cab);
    }
    /// HUBP `p`'s PENDING clears, its in-use address stays where it was.
    pub fn drop_pending(&self, p: usize) {
        self.st().pending[p & 3] = false;
    }

    /// Time passes; each vblank start crossed takes the flips asked for (VUPDATE right after it) while the OTG is
    /// unlocked.
    pub fn advance(&self, ns: u64) {
        let mut s = self.st();
        let period = s.timing.period_ns();
        let end = s.now + ns;
        loop {
            let next = (s.now / period + 1) * period;
            if next > end {
                break;
            }
            s.now = next;
            s.frame += 1;
            if s.locked() || s.stuck {
                continue;
            }
            for p in 0..4 {
                if !(s.lit[p] && s.pending[p]) {
                    continue;
                }
                let (a, h) = (s.requested[p], s.map.hubp[p]);
                let vmid = s.regs.get(&h.inuse_high).copied().unwrap_or(0) & f::HUBPREQ0_DCSURF_SURFACE_EARLIEST_INUSE_HIGH__SURFACE_EARLIEST_INUSE_VMID.mask;
                s.regs.insert(h.inuse, a as u32);
                s.regs.insert(h.inuse_high, vmid | (a >> 32) as u32);
                s.pending[p] = false;
            }
        }
        s.now = end;
    }

    pub fn read(&self, b: u32) -> u32 {
        let mut s = self.st();
        s.deepest = s.deepest.min(stack_at());
        if b == s.map.otg[s.otg].lock {
            s.lock_reads = s.lock_reads.saturating_add(1);
        }
        let v = s.answer(b);
        s.log.push(Access::R(b, v));
        v
    }

    pub fn write(&self, b: u32, v: u32) -> bool {
        let mut s = self.st();
        s.deepest = s.deepest.min(stack_at());
        let cab = s.cab.as_ref().is_some_and(|c| c.load(Ordering::SeqCst));
        if cab || !s.writable.contains(&b) || s.refuse == Some(b) || s.refuse_value == Some((b, v)) {
            s.refused.push((b, v));
            return false;
        }
        s.log.push(Access::W(b, v));
        let o = s.map.otg[s.otg];
        let lock = f::OTG0_OTG_MASTER_UPDATE_LOCK__OTG_MASTER_UPDATE_LOCK.mask;
        let ro = f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_PENDING.mask | f::HUBPREQ0_DCSURF_FLIP_CONTROL__HUBPREQ_MASTER_UPDATE_LOCK_STATUS.mask;
        let mut stored = v;
        if b == o.lock {
            stored = v & lock;
            s.lock_reads = 0;
        }
        if b == o.trigger {
            s.triggers += 1;
            stored = 0;
        }
        for p in 0..4 {
            let h = s.map.hubp[p];
            if b == h.flip {
                stored = v & !ro;
            }
            if b == h.addr {
                let hi = s.regs.get(&h.addr_high).copied().unwrap_or(0);
                s.requested[p] = hi_of(hi) | u64::from(v);
                s.pending[p] = true;
            }
        }
        s.regs.insert(b, stored);
        true
    }
}

impl St {
    fn locked(&self) -> bool {
        let o = self.map.otg[self.otg];
        self.regs.get(&o.lock).copied().unwrap_or(0) & f::OTG0_OTG_MASTER_UPDATE_LOCK__OTG_MASTER_UPDATE_LOCK.mask != 0
    }

    fn granted(&self) -> bool {
        self.locked() && self.grant_after.is_some_and(|n| self.lock_reads > n)
    }

    fn answer(&self, b: u32) -> u32 {
        let o = self.map.otg[self.otg];
        let stored = self.regs.get(&b).copied().unwrap_or(0);
        if b == o.position {
            let into = self.now % self.timing.period_ns();
            let line = (u64::from(self.timing.vblank_start) + into * 1000 / self.timing.line_ps) % u64::from(self.timing.v_total);
            return f::OTG0_OTG_STATUS_POSITION__OTG_VERT_COUNT.put(0, line as u32);
        }
        if b == o.frame_count {
            return f::OTG0_OTG_STATUS_FRAME_COUNT__OTG_FRAME_COUNT.put(0, self.frame as u32);
        }
        if b == o.lock {
            return f::OTG0_OTG_MASTER_UPDATE_LOCK__UPDATE_LOCK_STATUS.put(stored, u32::from(self.granted()));
        }
        for p in 0..4 {
            if b == self.map.hubp[p].flip {
                let v = f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_PENDING.put(stored, u32::from(self.pending[p]));
                return f::HUBPREQ0_DCSURF_FLIP_CONTROL__HUBPREQ_MASTER_UPDATE_LOCK_STATUS.put(v, u32::from(self.lit[p] && self.granted()));
            }
        }
        stored
    }
}

impl RegIo for FlipEngine {
    fn read32(&self, byte: u32) -> Option<u32> {
        Some(self.read(byte))
    }
    fn write32(&self, byte: u32, value: u32) -> bool {
        self.write(byte, value)
    }
}

/// The engine's clock: a sleep is time passing on the display.
pub struct EngineClock(pub Arc<FlipEngine>);

impl Clock for EngineClock {
    fn now_ns(&self) -> u64 {
        self.0.now()
    }
    fn sleep_ns(&self, ns: u64) {
        self.0.advance(ns);
    }
}

/// VRAM in RAM for a scanout buffer's window (`dcnscan::VramFb`), at a made-up bus address.
pub struct RamVram {
    bytes: SpinLock<Vec<u8>>,
    phys: u64,
}

impl RamVram {
    pub fn new(len: usize, phys: u64) -> RamVram {
        RamVram { bytes: SpinLock::named("amdgpu.rdna4.fakeflip.vram", vec![0; len]), phys }
    }
}

impl Vram for RamVram {
    fn len(&self) -> u64 {
        self.bytes.lock().len() as u64
    }
    fn phys(&self) -> u64 {
        self.phys
    }
    fn read64(&self, off: u64) -> Option<u64> {
        let mut b = [0u8; 8];
        (off.is_multiple_of(8) && self.read(off, &mut b)).then(|| u64::from_le_bytes(b))
    }
    fn write64(&self, off: u64, v: u64) -> bool {
        off.is_multiple_of(8) && self.write(off, &v.to_le_bytes())
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        let g = self.bytes.lock();
        let Some(src) = usize::try_from(off).ok().and_then(|o| g.get(o..o.checked_add(out.len())?)) else { return false };
        out.copy_from_slice(src);
        true
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        let mut g = self.bytes.lock();
        let Some(dst) = usize::try_from(off).ok().and_then(|o| g.get_mut(o..o.checked_add(data.len())?)) else { return false };
        dst.copy_from_slice(data);
        true
    }
    fn fill(&self, off: u64, len: u64, value: u64) -> bool {
        len.is_multiple_of(8) && (0..len / 8).all(|i| self.write64(off + 8 * i, value))
    }
    fn drain(&self) {}
}

/// kwin's later state in the trace (ODM 2:1 at 100.0088 s), not the firmware's (one OPP, `fakedcn`): HUBP1 scans the
/// same surface as HUBP0 on OTG0 with its clock on, each HUBP half the picture by its viewport, OTG0 fed by OPP0 and
/// OPP1. The flip's case of two HUBPs.
pub fn odm_two(dcn: &mut super::fakedcn::FakeDcn, map: &super::dcnmap::DcnMap) {
    use super::dcnmap::inst as i;
    let same = [i::HUBP_CNTL, i::HUBP_CLK, i::SURFACE_CONFIG, i::TILING, i::PITCH, i::ADDRESS_HIGH, i::ADDRESS, i::SURFACE_CONTROL, i::FLIP_CONTROL, i::VMID, i::INUSE_HIGH, i::INUSE];
    for r in same {
        let v = map.byte(r[0]).and_then(|b| dcn.regs.get(&b).copied()).unwrap_or(0);
        dcn.set(map, r[1], v);
    }
    let half = f::HUBP0_DCSURF_PRI_VIEWPORT_DIMENSION__PRI_VIEWPORT_WIDTH.put(1440 << 16, 1280);
    dcn.set(map, i::VIEWPORT[0], half);
    dcn.set(map, i::VIEWPORT[1], half);
    dcn.set(map, i::VIEWPORT_START[1], 1280);
    let odm = f::ODM0_OPTC_DATA_SOURCE_SELECT__OPTC_NUM_OF_INPUT_SEGMENT.put(0, 1);
    let odm = f::ODM0_OPTC_DATA_SOURCE_SELECT__OPTC_SEG1_SRC_SEL.put(odm, 1);
    dcn.set(map, i::ODM_SOURCE[0], f::ODM0_OPTC_DATA_SOURCE_SELECT__OPTC_SEG0_SRC_SEL.put(odm, 0));
}

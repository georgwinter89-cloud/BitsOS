//! Wave 45, item FR: one job frame on each of the five kernel rings and on SDMA0, after `ringtest` and `sdmatest`,
//! as Linux's `amdgpu_ib_schedule` frames a job (`amdgpu_fmt::jobframe` over `jobfuncs`): the VM block with the
//! client VMID's flush and the first job's PASID entry, its VM fence, the IB part with the HDP flush, the IB in the
//! client VMID, the user fence and the job fence. Each rung is one bounded step with a plain answer:
//!
//! | rung | ring | what must hold |
//! |---|---|---|
//! | job-gfx, job-comp0..3 | the five kernel rings in `ringstage::TEST_ORDER` | the fence slot reaches the job's number, two end-of-pipe entries (the VM fence's and the job's) arrive through the IH reader, the IB's write lands through the client VMID, the user fence holds its 64 bits |
//! | job-sdma0 | SDMA0's queue 0 | the same with two traps |
//!
//! The VMID and PASID are the trace's (`amdgpu_vm_grab_id` id 7, pasid 2 in trace-load.txt). The window is a client
//! VM of its own (`vm12::CardVm`, the tables Linux's update writes, by the CPU with one HDP flush per change): its
//! two pages, the IBs' and the targets', mapped readable, writeable and executable at `VA`, its page directory's
//! address in Linux's form (`pd_addr`, the VALID bit set as the trace's 0x3f7dff001) the base each frame's flush
//! gives VMID 7, and the hub walks those tables (the fake card's `fakevm12`). The job rungs stand outside the chain and
//! outside every stage: the command processor writes GFXHUB's client registers itself, which no stage's guard
//! lists, so they run on the fake card here and reach the real one only through the job half (wave 46,
//! plan/CONTRACTS.md 7a). What a rung takes it gives back when all passed: the VRAM pages and the user fences'
//! write-back slots; a failed rung keeps both (an engine may still write there).

use super::host::Card;
use super::ihring::IhUp;
use rdna4_core::mes12::Kq;
use super::jobfuncs;
use super::meskq::KernelQueue;
use super::messtage::q_stop;
use super::nbregs::NbRegs;
use super::ringih;
use super::ringops;
use super::ringstage::{TEST_ORDER, ring_name};
use super::sdmaih;
use super::sdmaq::{QStop, sys_read32, sys_read64, sys_write};
use super::stage::{Session, Stop, stop};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use amdgpu_fmt::jobframe::{self, Ib, Job, RingFuncs, RingNow};
use amdgpu_fmt::ring::{Kind, SDMA_IB_ALIGN_DW, pad_ib};
use amdgpu_fmt::{gfx12, sdma as pkt};
use core::ops::Range;
use super::vm12;
use amdgpu_fmt::pte12::{BoFlags, Place, uapi};
use amdgpu_fmt::vm12::Backing;
use rdna4_core::pte12::PAGE;

pub const RUNGS: [&str; 6] = ["job-gfx", "job-comp0", "job-comp1", "job-comp2", "job-comp3", "job-sdma0"];
pub const VMID: u8 = 7;
pub const PASID: u32 = 2;
/// The client VA of the window: the IBs' page, the targets' page.
pub const VA: u64 = 0x1_0000_0000;
pub const BYTES: u64 = 2 * PAGE;
/// The window's tables: the root and one table on each level below it, with room to spare.
pub const TABLE_BYTES: u64 = 8 * PAGE;
/// The job's fence context: a client's, so the ring switches context (the rings' IB tests ran with none).
pub const CTX: u64 = 1;
/// What a job's IB writes, and the user fences' first value (64 bits, so both halves count).
pub const SDMA_VALUE: u32 = 0x0B5E_55ED;
pub const USER_FENCE: u64 = 0x1_0000_0000;
const FENCE_POLLS: u32 = super::ringrungs::FENCE_POLLS;
const POLL_US: u64 = super::ringrungs::POLL_US;
/// How much longer the second entry may take once the fence stands.
const ENTRY_POLLS: u32 = super::ringrungs::EOP_POLLS;

/// The rungs' window: VRAM offsets, and the client view of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub vram: Range<u64>,
    /// The VM's tables (the root first).
    pub tables: Range<u64>,
    /// The context's base as the frames write it, the window's VA and the MC address behind it.
    pub pd: u64,
    pub va: u64,
    pub mc: u64,
    pub bytes: u64,
}

impl Plan {
    fn ib_va(&self, k: usize) -> u64 {
        self.va + k as u64 * 64
    }
    fn ib_mc(&self, k: usize) -> u64 {
        self.mc + k as u64 * 64
    }
    fn dst_va(&self, k: usize) -> u64 {
        self.va + PAGE + k as u64 * 16
    }
    fn dst_mc(&self, k: usize) -> u64 {
        self.mc + PAGE + k as u64 * 16
    }

    /// Both ranges back with the session's VRAM manager.
    fn give_back(&self, bump: &mut super::vram::Bump) -> bool {
        bump.give_back(&self.vram) & bump.give_back(&self.tables)
    }
}

/// The window: its pages and tables from the session's VRAM manager, the client VM written into the tables
/// through `card` (VRAM by MC address, as a stage's `Io`) with the HDP flushes of `n`'s registers. Nothing of it
/// stays taken when the VM cannot be written.
pub fn plan(s: &mut Session, card: &mut dyn Card, n: &NbRegs) -> Option<Plan> {
    let (l, f) = (s.nb.gart.as_ref()?.l, s.flush_regs(n)?);
    let mc_base = s.layout.as_ref()?.mc_base;
    let bump = s.bump.as_mut()?;
    let vram = bump.take("job rungs", BYTES, PAGE).ok()?;
    let Ok(tables) = bump.take("job rung tables", TABLE_BYTES, PAGE) else {
        bump.give_back(&vram);
        return None;
    };
    let mut pool = vm12::Bump::new(tables.clone());
    let mut t = vm12::HwTables { hw: card.hw(), l, pool: &mut pool, failed: None, writes: 0 };
    let rwx = uapi::PAGE_READABLE | uapi::PAGE_WRITEABLE | uapi::PAGE_EXECUTABLE;
    let made = vm12::CardVm::new(&mut t, &f, PASID).and_then(|mut vm| {
        let backing = Backing::Vram(alloc::vec![(vram.start, BYTES / PAGE)]);
        vm.map(&mut t, &f, VA, BYTES, backing, Place::Vram { bus_cached: false }, BoFlags::default(), rwx).map(|_| vm)
    });
    let p = Plan { pd: 0, va: VA, mc: mc_base + vram.start, bytes: BYTES, vram, tables };
    match made {
        Ok(vm) => Some(Plan { pd: vm.pd_addr(), ..p }),
        Err(_) => {
            p.give_back(bump);
            None
        }
    }
}

/// How a rung learns that its entries came: the session's IH reader at a stage's time (`Reader`), the IH hooks'
/// counts once the job half runs (wave 46, `jobhalf`), where the IH thread reads the rings and a stage's reader
/// must not.
pub trait Entries {
    /// What came since the last look is in the counts.
    fn poll(&mut self, card: &mut dyn Card);
    /// End-of-pipe entries of a kernel queue, and traps of SDMA engine `i`, so far.
    fn eops(&self, k: &Kq) -> u64;
    fn traps(&self, i: u32) -> u64;
}

/// The session's reader, read through the stage's own card (`sdmaih::read`).
pub struct Reader<'a> {
    pub ih: &'a mut IhUp,
    pub n: &'a NbRegs,
}

impl Entries for Reader<'_> {
    fn poll(&mut self, card: &mut dyn Card) {
        sdmaih::read(self.ih, card, self.n);
    }
    fn eops(&self, k: &Kq) -> u64 {
        ringih::eops(self.ih, k)
    }
    fn traps(&self, i: u32) -> u64 {
        sdmaih::traps(self.ih, i)
    }
}

/// What the rungs run on: MES's kernel queues with their write pointers and fence numbers, SDMA's queues.
pub struct Rings<'a> {
    pub mes: &'a mut super::messtage::Up,
    pub wptr: &'a mut [u64; 5],
    pub seq: &'a mut [u32; 5],
    pub sdma: &'a mut super::sdmastage::Up,
}

struct Rig<'a> {
    card: &'a mut dyn Card,
    n: &'a NbRegs,
    /// NBIF's HDP flush (done, request) dwords.
    hdp: (u32, u32),
    entries: &'a mut dyn Entries,
    out: &'a mut Vec<String>,
    done: Vec<(&'static str, bool)>,
}

struct Ran {
    seq: u32,
    polls: u32,
    entries: u64,
}

fn mem_stop(mc: u64) -> Stop {
    stop("der Speicher der Karte lässt sich nicht lesen oder beschreiben", format!("VRAM at mc {mc:#x}"))
}

impl Rig<'_> {
    fn rung(&mut self, name: &'static str, pass: bool, plain: &'static str, detail: String) -> Result<(), Stop> {
        self.done.push((name, pass));
        klog::event!(Info, "gx", "rdna4.job.rung", rung = name, pass = pass, what = detail.as_str(); "a job rung ended");
        self.out.push(format!("rung {name}: {}: {detail}", if pass { "PASS" } else { "FAIL" }));
        if pass { Ok(()) } else { Err(stop(plain, format!("rung {name}: {detail}"))) }
    }

    fn vram_write(&mut self, mc: u64, words: &[u32]) -> Result<(), Stop> {
        let b: Vec<u8> = words.iter().flat_map(|d| d.to_le_bytes()).collect();
        if self.card.hw().mem_write(mc, &b) { Ok(()) } else { Err(mem_stop(mc)) }
    }

    fn vram_read32(&mut self, mc: u64) -> Result<u32, Stop> {
        let mut b = [0u8; 4];
        if self.card.hw().mem_read(mc, &mut b) { Ok(u32::from_le_bytes(b)) } else { Err(mem_stop(mc)) }
    }

    /// The fence slot polled for `seq`, the IH rings read at each poll, until `entries` (counted since `before`)
    /// came as well or the extra polls ran out.
    fn wait(&mut self, fence_sys: u64, seq: u32, want: u64, count: &dyn Fn(&dyn Entries) -> u64, what: &str) -> Result<Ran, Stop> {
        let before = count(self.entries);
        let (mut polls, mut fenced, mut extra) = (0, false, 0);
        loop {
            polls += 1;
            fenced = fenced || sys_read32(self.card, fence_sys).map_err(q_stop)? == seq;
            self.entries.poll(self.card);
            let entries = count(self.entries) - before;
            if fenced && (entries >= want || extra >= ENTRY_POLLS) {
                return Ok(Ran { seq, polls, entries });
            }
            if fenced {
                extra += 1;
            } else if polls >= FENCE_POLLS {
                let got = sys_read32(self.card, fence_sys).map_err(q_stop)?;
                return Err(stop("ein Auftrag mit eigenem Adressraum wurde nicht beendet", format!("{what}: fence {seq} did not come within {FENCE_POLLS} polls {POLL_US} us apart (the slot reads {got})")));
            }
            self.card.hw().delay_us(POLL_US);
        }
    }
}

/// Every rung in order on `card`, which reaches VRAM by MC address as a stage's `Io` does (`guard::Mc`), over the
/// session's rings and IH reader. The rungs' record and the result; on a pass the window's pages are back with the
/// session's manager.
pub fn run(s: &mut Session, card: &mut dyn Card, n: &NbRegs, hdp: (u32, u32), p: &Plan, out: &mut Vec<String>) -> (Vec<(&'static str, bool)>, Result<(), Stop>) {
    let Session { mes, rings, sdma, nb, bump, .. } = s;
    let (Some(up), Some(sup), Some(ih)) = (mes.up.as_mut(), sdma.up.as_mut(), nb.ih.as_mut()) else {
        return (Vec::new(), Err(stop("Reihenfolge stimmt nicht", "the job rungs need MES, SDMA and the IH of this boot")));
    };
    if !(rings.eop_on && rings.rungs.iter().all(|r| r.1) && !rings.rungs.is_empty() && sdma.rungs.iter().all(|r| r.1) && !sdma.rungs.is_empty()) {
        return (Vec::new(), Err(stop("zuerst die Befehlsringe und die Kopiereinheit erproben", "the job rungs stand on ringtest and sdmatest of this boot, every rung passed")));
    }
    sdmaih::register(ih);
    ringih::register(ih);
    let r = Rings { mes: up, wptr: &mut rings.wptr, seq: &mut rings.seq, sdma: sup };
    let (done, res) = run_on(r, &mut Reader { ih, n }, card, n, hdp, p, out);
    if res.is_ok() {
        let back = bump.as_mut().is_some_and(|b| p.give_back(b));
        out.push(format!("given back: the user fences' write-back slots, vram {:#x}..{:#x} and the tables {:#x}..{:#x}: {}", p.vram.start, p.vram.end, p.tables.start, p.tables.end, if back { "yes" } else { "it was not the manager's" }));
    }
    (done, res)
}

/// Every rung in order on `rings`, each fence's entries counted by `entries`. On a pass the user fences'
/// write-back slots are back; the window is the caller's to give back (the session's manager's at a stage's time,
/// a heap object of the runtime's once the job half runs, wave 46). A failed rung keeps its slot and the caller
/// keeps the window (an engine may still write there).
pub fn run_on(rings: Rings, entries: &mut dyn Entries, card: &mut dyn Card, n: &NbRegs, hdp: (u32, u32), p: &Plan, out: &mut Vec<String>) -> (Vec<(&'static str, bool)>, Result<(), Stop>) {
    let Rings { mes: up, wptr, seq, sdma: sup } = rings;
    let mut r = Rig { card, n, hdp, entries, out, done: Vec::new() };
    let res = (|| {
        for (k, i) in TEST_ORDER.into_iter().enumerate() {
            cp_job(&mut r, up, wptr, seq, p, k, i)?;
        }
        sdma_job(&mut r, sup, p, TEST_ORDER.len())
    })();
    if res.is_err() {
        r.out.push(format!("kept after the failed rung (an engine may still write there): vram {:#x}..{:#x}, the tables {:#x}..{:#x} and the rung's write-back slot", p.vram.start, p.vram.end, p.tables.start, p.tables.end));
    }
    (r.done, res)
}

/// One job on kernel queue `i`, the `k`-th rung.
#[allow(clippy::too_many_arguments)] // the queue's pointers and the rung's place
fn cp_job(r: &mut Rig, up: &mut super::messtage::Up, wptr: &mut [u64; 5], seq: &mut [u32; 5], p: &Plan, k: usize, i: usize) -> Result<(), Stop> {
    let q = KernelQueue::of(up, i).ok_or_else(|| stop("Reihenfolge stimmt nicht", "no such kernel queue"))?;
    let name = ring_name(&q.kq);
    let f = jobfuncs::cp(r.n, r.hdp, &q.kq).ok_or_else(|| stop("Bauteilliste nennt die Register nicht", "GFXHUB's or the IH's registers have no place in BAR5"))?;
    let mut ib = Vec::new();
    gfx12::ib_test(&mut ib, p.dst_va(k)).map_err(ringops::enc).map_err(q_stop)?;
    r.vram_write(p.ib_mc(k), &ib)?;
    r.vram_write(p.dst_mc(k), &[gfx12::RING_TEST_POISON])?;
    let slot = up.pool.get().map_err(|e| q_stop(QStop::Slots(e)))?;
    sys_write(r.card, up.place.slot_sys(slot), &0u64.to_le_bytes()).map_err(q_stop)?;
    let ibs = [Ib { addr: p.ib_va(k), len_dw: ib.len() as u32 }];
    let uf = USER_FENCE + k as u64;
    let job = Job { vmid: VMID, vm: true, ibs: &ibs, ctx: CTX, explicit_sync: false, flush: Some(p.pd), pasid: (k == 0).then_some(PASID), cleaner: false, mem_sync: false, secure: false, user_fence: Some((up.place.slot_mc(slot), uf)) };
    let now = RingNow { wptr: wptr[i], sync_seq: seq[i], current_ctx: 0, fence_addr: up.place.slot_mc(q.slots.fence), cond_exe_addr: up.place.slot_mc(q.slots.cond_exe) };
    let fr = jobframe::schedule(&f, &now, &job).map_err(|e| stop("ein Auftrag lässt sich nicht zusammenstellen", format!("ring {name}: {e:?}")))?;
    let kq = q.kq;
    let count = move |e: &dyn Entries| e.eops(&kq);
    wptr[i] = ringops::commit(r.card, &up.place, &q, now.wptr, &fr.words).map_err(q_stop)?;
    seq[i] = fr.seq;
    let ran = r.wait(up.place.slot_sys(q.slots.fence), fr.seq, 2, &count, &name)?;
    let (got, held) = (r.vram_read32(p.dst_mc(k))?, sys_read64(r.card, up.place.slot_sys(slot)).map_err(q_stop)?);
    up.pool.free(slot).map_err(|e| q_stop(QStop::Slots(e)))?;
    let pass = got == gfx12::RING_TEST_VALUE && held == uf && ran.entries == 2;
    let detail = format!("ring {name}: {} dwords from {:#x} (VM block with VMID {VMID}'s flush{}, VM fence {:?}), fence {} after {} polls, end-of-pipe entries {} (want 2), the IB's write in VMID {VMID} reads {got:#010x} (want 0xdeadbeef), the user fence {held:#x} (want {uf:#x})", fr.body_dw, now.wptr, if k == 0 { " and PASID entry" } else { "" }, fr.vm_seq, ran.seq, ran.polls, ran.entries);
    r.rung(RUNGS[k], pass, "ein Auftrag mit eigenem Adressraum ist falsch gelaufen", detail)
}

/// One job on SDMA0's queue, the `k`-th rung.
fn sdma_job(r: &mut Rig, up: &mut super::sdmastage::Up, p: &Plan, k: usize) -> Result<(), Stop> {
    let place = up.place;
    let q = &mut up.q[0];
    q.read_rptr(r.card, &place).map_err(q_stop)?;
    let burst = matches!(q.kind(), Kind::Sdma { burst_nop: true });
    let f = jobfuncs::sdma(r.n, r.hdp, 0, burst).ok_or_else(|| stop("Bauteilliste nennt die Register nicht", "GFXHUB's or the IH's registers have no place in BAR5"))?;
    let mut ib = Vec::new();
    pkt::write_linear(&mut ib, p.dst_va(k), &[SDMA_VALUE]).map_err(ringops::enc).map_err(q_stop)?;
    pad_ib(q.kind(), &mut ib, SDMA_IB_ALIGN_DW).map_err(|e| q_stop(QStop::Ring(e.into())))?;
    r.vram_write(p.ib_mc(k), &ib)?;
    r.vram_write(p.dst_mc(k), &[rdna4_core::sdma7::POISON])?;
    let slot = up.pool.get().map_err(|e| q_stop(QStop::Slots(e)))?;
    sys_write(r.card, place.slot_sys(slot), &0u64.to_le_bytes()).map_err(q_stop)?;
    let q = &mut up.q[0];
    let ibs = [Ib { addr: p.ib_va(k), len_dw: ib.len() as u32 }];
    let uf = USER_FENCE + k as u64;
    let job = Job { vmid: VMID, vm: true, ibs: &ibs, ctx: CTX, explicit_sync: false, flush: Some(p.pd), pasid: None, cleaner: false, mem_sync: false, secure: false, user_fence: Some((place.slot_mc(slot), uf)) };
    let now = RingNow { wptr: q.wptr(), sync_seq: q.seq, current_ctx: 0, fence_addr: place.slot_mc(q.slots.fence), cond_exe_addr: place.slot_mc(q.slots.cond_exe) };
    let fr = jobframe::schedule(&f, &now, &job).map_err(|e| stop("ein Auftrag lässt sich nicht zusammenstellen", format!("sdma0: {e:?}")))?;
    debug_assert_eq!(fr.after.wptr & f.align_mask(), 0);
    q.submit(r.card, &place, &fr.words).map_err(q_stop)?;
    q.seq = fr.seq;
    let count = |e: &dyn Entries| e.traps(0);
    let ran = r.wait(place.slot_sys(q.slots.fence), fr.seq, 2, &count, "sdma0")?;
    let (got, held) = (r.vram_read32(p.dst_mc(k))?, sys_read64(r.card, place.slot_sys(slot)).map_err(q_stop)?);
    up.pool.free(slot).map_err(|e| q_stop(QStop::Slots(e)))?;
    let pass = got == SDMA_VALUE && held == uf && ran.entries == 2;
    let detail = format!("sdma0: {} dwords from {:#x} (VM block with VMID {VMID}'s flush, VM fence {:?}), fence {} after {} polls, traps {} (want 2), the IB's write in VMID {VMID} reads {got:#010x} (want {SDMA_VALUE:#010x}), the user fence {held:#x} (want {uf:#x})", fr.body_dw, now.wptr, fr.vm_seq, ran.seq, ran.polls, ran.entries);
    r.rung(RUNGS[k], pass, "ein Auftrag der Kopiereinheit mit eigenem Adressraum ist falsch gelaufen", detail)
}

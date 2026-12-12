//! Wave 45, the joins of its five items, in the kernel and on the host: on the fake card after RT's start ran the
//! whole chain (`cardboot::run` over `messung::RUN`), the runtime is made from the chain's heap (`cardrt`, MM's
//! heap and VM's client VMs), and on the same card:
//!
//! - `heap_vm`: a client VM whose tables come from MM's table heap; FR's job frames on the five kernel rings and
//!   SDMA0 run through those tables in VMID 7 (`jobrungs::run`); unmapped and destroyed, every table is back;
//! - `dry`: a map that finds the heap empty rolls back to the tables it held, and a VM that finds no room for its
//!   root is refused with its PASID free again;
//! - `two_vms`: two VMs map the same address to different pages, and each job's flush gives the hub the VM's own
//!   tables;
//! - `hooks`: RT's IH hooks take FR's fences (two end-of-pipe entries of a VM job) and VM's fault (VMID 7 with the
//!   VM's PASID and the hub's status the reader read) through the reader, as the IH thread hands them on;
//! - `runhw`: the runtime's own `Hw` (`runhw::RunHw`, over the owner's VRAM mapping and BAR5 on the card, over the
//!   model here) writes a VM's tables the hub then walks, reaches no register but the HDP flush's, and writes no
//!   VRAM outside the heap's live objects;
//! - `ownerio`: the heap's windows are slices of one VRAM mapping, never past it;
//! - `boot_look`: DR's display look before the first stage and after the last, in the start's report, the same
//!   both times and in no line of the chain's.
//!
//! The windows of the heap go to a 16 GiB fake BAR0 that keeps only written pages (`fakebar`); the tables are written
//! into the model through its MC addresses, as the runtime's `Hw` writes them through the owner's mapping. Every
//! phase in a function of its own: the stage budget holds for each (`STAGE_STACK`).

use crate::devs::Key;
use crate::gpucore::psp::Hw;
use crate::rdna4::attach::{Attached, BarFact};
use crate::rdna4::cardboot::{self, Outcome};
use crate::rdna4::cardbootfake::FakeChip;
use crate::rdna4::cardrt::{self, CardRt, RtInputs};
use crate::rdna4::fakebar::{CountingHdp, FakeBar};
use crate::rdna4::fakefiles::model;
use crate::rdna4::fakeih::ModelIo;
use crate::rdna4::fakemodel::{Model, STAGE_STACK, stack_at};
use crate::rdna4::guard::Mc;
use crate::rdna4::ihhooks::Table;
use crate::rdna4::jobrungs::{self, Plan, VA};
use crate::rdna4::messfake::Fake;
use crate::hw::heap::{CarveIo, MemKind};
use crate::rdna4::cardcarve::HdpFlush;
use crate::rdna4::meskq::KernelQueue;
use crate::rdna4::ownerio::{OwnerIo, RegHdp};
use crate::rdna4::runhw::{RegIo, RunHw};
use crate::rdna4::vramio::Vram;
use crate::rdna4::nbregs::NbRegs;
use crate::rdna4::regs14::Regs14;
use crate::rdna4::sdmaregs::SdmaRegs;
use crate::rdna4::stage::Session;
use crate::rdna4::vmhub::HubStop;
use crate::rdna4::vramheap::Use;
use crate::rdna4::{jobfuncs, ringops};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use amdgpu_fmt::gfx12;
use amdgpu_fmt::jobframe::{self, Ib, Job, RingNow};
use amdgpu_fmt::pte12::{BoFlags, Place, uapi};
use amdgpu_fmt::vm12::Backing;
use core::ops::Range;
use ktest::kassert;

const P: u64 = 4096;
const RWX: u32 = uapi::PAGE_READABLE | uapi::PAGE_WRITEABLE | uapi::PAGE_EXECUTABLE;
const VRAM: Place = Place::Vram { bus_cached: false };

/// The fake card after RT's start brought the whole chain up; its stage calls are held under `key` (tests run side
/// by side).
#[inline(never)]
pub(crate) fn booted(key: u8) -> Result<FakeChip, String> {
    let fake = Fake::new(crate::ktests_devs::card_facts(Key::new(0, 4, 0, 0)), model()).ok_or("the measured card did not attach")?;
    let mut c = FakeChip::new(Box::new(fake));
    c.key = Key::new(0, key, 0, 0);
    let r = cardboot::run(&mut c, crate::hw::boot::BOUND_NS);
    kassert!(r.outcome == Outcome::Up(crate::rdna4::cardbootfake::KEPT), "the start stopped: {:?}", r.outcome);
    kassert!(r.deepest <= STAGE_STACK, "a stage reached the card {} bytes below the start", r.deepest);
    Ok(c)
}

pub(crate) fn regs(att: &Attached) -> Result<(NbRegs, (u32, u32)), String> {
    let n = Regs14::from(&att.discovery).and_then(|x| NbRegs::from(&att.discovery, &x)).ok_or("the table does not name the registers")?;
    let hdp = SdmaRegs::from(&att.discovery).and_then(|x| x.hdp_flush_dwords()).ok_or("NBIF's HDP flush registers")?;
    Ok((n, hdp))
}

/// The runtime out of the chain's session, over the fake BAR0.
#[inline(never)]
pub(crate) fn runtime(c: &mut FakeChip) -> Result<CardRt, String> {
    let (n, _) = regs(&c.fake.att)?;
    let bar0: BarFact = c.fake.facts.bar0.ok_or("no BAR0")?;
    let i = RtInputs { bar0, raw: Arc::new(FakeBar::new()), hdp: Arc::new(CountingHdp::default()), tcc: 32, gtt_total: 64 << 20 };
    let rt = cardrt::make(&mut c.fake.s, &n, i)?;
    kassert!(c.fake.s.bump.is_none(), "the session kept the heap the runtime took");
    Ok(rt)
}

/// The model at MC addresses, as the runtime's `Hw` reaches VRAM.
pub(crate) fn mc(s: &Session, m: Model) -> Result<Mc<Model>, String> {
    let l = s.layout.clone().ok_or("no layout")?;
    Ok(Mc { hw: m, base: l.mc_base, bytes: l.vram_bytes })
}

/// `pages` of VRAM as one kernel object of the heap.
pub(crate) fn object(rt: &CardRt, what: &'static str, pages: u64) -> Result<(u32, Range<u64>), String> {
    rt.mem.heap.lock().create(what, pages * P, P, Use::Kernel).map_err(|e| format!("{what}: {e:?}"))
}

/// A VM with `data` (two pages: the IBs', the targets') at `VA`.
pub(crate) fn vm_over(rt: &CardRt, card: &mut dyn Hw, data: &Range<u64>) -> Result<u32, String> {
    let mut v = rt.vms.lock();
    let pasid = v.create(card).map_err(|e| format!("create: {e:?}"))?;
    v.map(card, pasid, VA, 2 * P, Backing::Vram(alloc::vec![(data.start, 2)]), VRAM, BoFlags::default(), RWX).map_err(|e| format!("map: {e:?}"))?;
    Ok(pasid)
}

/// The rungs' window over a VM of the runtime.
fn plan(rt: &CardRt, card: &Mc<Model>, pasid: u32, data: &Range<u64>) -> Result<Plan, String> {
    let pd = rt.vms.lock().pd_addr(pasid).ok_or("no such VM")?;
    Ok(Plan { vram: data.clone(), tables: 0..0, pd, va: VA, mc: card.base + data.start, bytes: 2 * P })
}

#[inline(never)]
fn rungs(c: &mut FakeChip, card: &mut Mc<Model>, p: &Plan) -> Result<usize, String> {
    let (n, hdp) = regs(&c.fake.att)?;
    card.hw.deepest = usize::MAX;
    let top = stack_at();
    let mut out = Vec::new();
    let (done, res) = jobrungs::run(&mut c.fake.s, card, &n, hdp, p, &mut out);
    let why = res.as_ref().err().map(|e| format!("{} ({})", e.0, e.1));
    kassert!(why.is_none() && done.len() == jobrungs::RUNGS.len() && done.iter().all(|d| d.1), "{why:?}\n{}", out.join("\n"));
    kassert!(card.hw.refused.is_empty(), "the model refused: {:?}", card.hw.refused);
    Ok(top.saturating_sub(card.hw.deepest))
}

fn read32(card: &mut Mc<Model>, mc: u64) -> Result<u32, String> {
    let mut b = [0u8; 4];
    kassert!(card.mem_read(mc, &mut b), "VRAM at {mc:#x}");
    Ok(u32::from_le_bytes(b))
}

pub(crate) fn heap_vm() -> ktest::TestResult {
    let mut c = booted(0x50)?;
    let rt = runtime(&mut c)?;
    let before = rt.mem.heaps.bytes();
    let (h, data) = object(&rt, "join data", 2)?;
    let mut card = mc(&c.fake.s, c.fake.m.take().ok_or("no model")?)?;
    let pasid = vm_over(&rt, &mut card, &data)?;
    // The root and one table on each level below it, all four pages of the table heap's slabs.
    let held = rt.vms.lock().tables(pasid);
    let now = rt.mem.heaps.bytes();
    kassert!(held == Some(4) && now.table_used == before.table_used + 4 * P, "tables {held:?}, the heap's used tables {:#x} -> {:#x}", before.table_used, now.table_used);
    let p = plan(&rt, &card, pasid, &data)?;
    let deep = rungs(&mut c, &mut card, &p)?;
    kassert!(deep <= STAGE_STACK, "the rungs reached the card {deep} bytes deep");
    kassert!(card.hw.gc.vm.ring_flushes.len() == jobrungs::RUNGS.len() && card.hw.gc.vm.taken(jobrungs::VMID) == p.pd, "{:?}", card.hw.gc.vm.ring_flushes);
    let mut v = rt.vms.lock();
    v.unmap(&mut card, pasid, VA).map_err(|e| format!("unmap: {e:?}"))?;
    v.destroy(pasid).map_err(|e| format!("destroy: {e:?}"))?;
    kassert!(v.is_empty() && rt.mem.heaps.bytes().table_used == before.table_used, "tables left in the heap: {:#x}", rt.mem.heaps.bytes().table_used);
    drop(v);
    kassert!(rt.mem.heap.lock().release(h), "the data object");
    crate::ktests_rdna4heap::whole(&rt.mem.heap.lock(), "after the join")
}
ktest::ktest!("gx.rdna4.join.heap_vm", Safe, heap_vm);

pub(crate) fn dry() -> ktest::TestResult {
    let mut c = booted(0x51)?;
    let rt = runtime(&mut c)?;
    let mut card = mc(&c.fake.s, c.fake.m.take().ok_or("no model")?)?;
    let (_, data) = object(&rt, "join data", 2)?;
    let pasid = rt.vms.lock().create(&mut card).map_err(|e| format!("{e:?}"))?;
    // Nothing free in VRAM any more, and the table slab's last pages held elsewhere.
    crate::ktests_rdna4heap::fill(&mut rt.mem.heap.lock(), Use::Kernel);
    let mut taken = Vec::new();
    while let Some(t) = rt.mem.heaps.alloc_table() {
        taken.push(t);
    }
    let used = rt.mem.heaps.bytes().table_used;
    let r = rt.vms.lock().map(&mut card, pasid, VA, 2 * P, Backing::Vram(alloc::vec![(data.start, 2)]), VRAM, BoFlags::default(), RWX);
    kassert!(matches!(r, Err(HubStop::Vm(_))), "a map with no table left: {r:?}");
    kassert!(rt.vms.lock().tables(pasid) == Some(1) && rt.mem.heaps.bytes().table_used == used, "the map did not roll back to the root");
    let second = rt.vms.lock().create(&mut card);
    let left = rt.vms.lock().len();
    kassert!(matches!(second, Err(HubStop::Vm(_))) && left == 1, "a VM without room for its root: {second:?}");
    for t in taken {
        rt.mem.heaps.free_table(t);
    }
    // With the tables back a VM is made again: its PASID the next after the refused one's, as Linux's cyclic
    // allocator goes on from the last it handed out (`xa_alloc_cyclic`), and two VMs live.
    let third = rt.vms.lock().create(&mut card).map_err(|e| format!("{e:?}"))?;
    let now = rt.vms.lock().len();
    kassert!(third == pasid + 2 && now == 2, "PASID {third} after {pasid}, {now} VMs");
    Ok(())
}
ktest::ktest!("gx.rdna4.join.dry", Safe, dry);

pub(crate) fn two_vms() -> ktest::TestResult {
    let mut c = booted(0x52)?;
    let rt = runtime(&mut c)?;
    let mut card = mc(&c.fake.s, c.fake.m.take().ok_or("no model")?)?;
    let ((_, a), (_, b)) = (object(&rt, "join a", 2)?, object(&rt, "join b", 2)?);
    let (pa, pb) = (vm_over(&rt, &mut card, &a)?, vm_over(&rt, &mut card, &b)?);
    let (da, db) = {
        let v = rt.vms.lock();
        (v.pd_addr(pa), v.pd_addr(pb))
    };
    kassert!(pa != pb && da != db, "two VMs, one directory");
    let p = plan(&rt, &card, pa, &a)?;
    rungs(&mut c, &mut card, &p)?;
    let at_a = card.base + a.start + P;
    kassert!(read32(&mut card, at_a)? == gfx12::RING_TEST_VALUE, "VM A's first target");
    kassert!(card.mem_write(at_a, &[0u8; 4096]), "A's targets cleared");
    // The same address in VM B: each frame gives VMID 7 B's directory, the hub walks B's tables, A's page stays.
    let p = plan(&rt, &card, pb, &b)?;
    rungs(&mut c, &mut card, &p)?;
    let at_b = card.base + b.start + P;
    kassert!(read32(&mut card, at_b)? == gfx12::RING_TEST_VALUE, "VM B's first target");
    kassert!(read32(&mut card, at_a)? == 0, "a job of VM B wrote VM A's page");
    Ok(())
}
ktest::ktest!("gx.rdna4.join.two_vms", Safe, two_vms);

/// One job of VMID 7 on kernel queue `i` with `ib`, framed and committed; the entries the reader then takes go to
/// `hooks`, as the IH thread hands them on. The queue's (me, pipe, queue).
#[inline(never)]
pub(crate) fn job(c: &mut FakeChip, card: &mut Mc<Model>, i: usize, pd: u64, pasid: Option<u32>, ib: Ib, hooks: &crate::rdna4::ihhooks::Hooks) -> Result<(u32, u32, u32), String> {
    let (n, hdp) = regs(&c.fake.att)?;
    let s = &mut c.fake.s;
    let up = s.mes.up.as_ref().ok_or("MES")?;
    let q = KernelQueue::of(up, i).ok_or("no such queue")?;
    let f = jobfuncs::cp(&n, hdp, &q.kq).ok_or("the queue's registers")?;
    let ibs = [ib];
    let job = Job { vmid: jobrungs::VMID, vm: true, ibs: &ibs, ctx: 9, explicit_sync: false, flush: Some(pd), pasid, cleaner: false, mem_sync: false, secure: false, user_fence: None };
    let now = RingNow { wptr: s.rings.wptr[i], sync_seq: s.rings.seq[i], current_ctx: 0, fence_addr: up.place.slot_mc(q.slots.fence), cond_exe_addr: up.place.slot_mc(q.slots.cond_exe) };
    let fr = jobframe::schedule(&f, &now, &job).map_err(|e| format!("the frame: {e:?}"))?;
    s.rings.wptr[i] = ringops::commit(card, &up.place, &q, now.wptr, &fr.words).map_err(|e| format!("the commit: {e:?}"))?;
    s.rings.seq[i] = fr.seq;
    let ih = s.nb.ih.as_mut().ok_or("the IH")?;
    let sys = ih.place.sys;
    ih.reader.process_with(&mut ModelIo { m: &mut card.hw, sys }, &mut |iv, f| {
        hooks.take(iv, f);
    });
    Ok((q.kq.me, q.kq.pipe, q.kq.queue))
}

pub(crate) fn hooks() -> ktest::TestResult {
    let mut c = booted(0x53)?;
    let rt = runtime(&mut c)?;
    let table = Table::new("amdgpu.rdna4.join.hooks");
    cardrt::register(&rt, c.key, &table);
    let hooks = table.of(c.key);
    kassert!(hooks.names().len() == 4, "{:?}", hooks.names());
    let mut card = mc(&c.fake.s, c.fake.m.take().ok_or("no model")?)?;
    let (_, data) = object(&rt, "join data", 2)?;
    let pasid = vm_over(&rt, &mut card, &data)?;
    let pd = rt.vms.lock().pd_addr(pasid).ok_or("no VM")?;
    let mut ib = Vec::new();
    gfx12::ib_test(&mut ib, VA + P).map_err(|e| format!("{e:?}"))?;
    let words: Vec<u8> = ib.iter().flat_map(|d| d.to_le_bytes()).collect();
    kassert!(card.mem_write(card.base + data.start, &words), "the IB");
    // A VM job: the VM fence's entry and the job's, both through the hooks.
    let (me, pipe, queue) = job(&mut c, &mut card, 0, pd, Some(pasid), Ib { addr: VA, len_dw: ib.len() as u32 }, &hooks)?;
    kassert!(rt.fences.eops(me, pipe, queue) == 2 && rt.faults.count() == 0, "end-of-pipe entries {} of ring {me}.{pipe}.{queue}", rt.fences.eops(me, pipe, queue));
    let target = card.base + data.start + P;
    kassert!(read32(&mut card, target)? == gfx12::RING_TEST_VALUE, "the IB's write in VMID 7");
    // An IB at an address the VM does not map, on another ring: one fault with VMID 7 and the VM's PASID.
    job(&mut c, &mut card, 1, pd, None, Ib { addr: VA + 16 * P, len_dw: ib.len() as u32 }, &hooks)?;
    let noted = rt.faults.noted();
    kassert!(rt.faults.count() == 1 && noted.len() == 1, "faults {:?}", noted);
    kassert!(noted[0].vmid == jobrungs::VMID && u32::from(noted[0].pasid) == pasid && noted[0].addr == VA + 16 * P, "{:?}", noted[0]);
    // The hub's status as the reader read and cleared it (a later read finds it empty): a fetch, so a read by both
    // the entry's flag and the status' RW bit.
    let last = c.fake.s.nb.ih.as_ref().and_then(|ih| ih.reader.faults.last).ok_or("the reader kept no fault")?;
    let st = noted[0].status;
    kassert!(st != 0 && st == last.status && rdna4_core::fault12::st::RW.get(st) == 0 && !noted[0].write, "status {st:#x}, the reader's {:#x}", last.status);
    Ok(())
}
ktest::ktest!("gx.rdna4.join.hooks", Safe, hooks);

/// The model as the owner's mappings would show it: VRAM by offset (`Vram`), the registers by byte (`RegIo`).
struct ModelBar(ksync::SpinLock<Model>, u64);

impl Vram for ModelBar {
    fn len(&self) -> u64 {
        self.1
    }
    fn phys(&self) -> u64 {
        0
    }
    fn read64(&self, off: u64) -> Option<u64> {
        let mut b = [0u8; 8];
        (off.is_multiple_of(8) && self.0.lock().mem_read(off, &mut b)).then(|| u64::from_le_bytes(b))
    }
    fn write64(&self, off: u64, v: u64) -> bool {
        off.is_multiple_of(8) && self.0.lock().mem_write64(off, v)
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        self.0.lock().mem_read(off, out)
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        self.0.lock().mem_write(off, data)
    }
    fn fill(&self, off: u64, len: u64, value: u64) -> bool {
        (0..len / 8).all(|i| self.write64(off + i * 8, value))
    }
    fn drain(&self) {}
}

impl RegIo for ModelBar {
    fn read32(&self, byte: u32) -> Option<u32> {
        self.0.lock().reg_read(byte)
    }
    fn write32(&self, byte: u32, value: u32) -> bool {
        self.0.lock().reg_write(byte, value)
    }
}

pub(crate) fn runhw() -> ktest::TestResult {
    let mut c = booted(0x56)?;
    let rt = runtime(&mut c)?;
    let (n, _) = regs(&c.fake.att)?;
    let f = c.fake.s.flush_regs(&n).ok_or("no flush registers")?;
    let l = c.fake.s.layout.clone().ok_or("no layout")?;
    let (_, data) = object(&rt, "join data", 2)?;
    let bar = ModelBar(ksync::SpinLock::named("amdgpu.rdna4.join.model", c.fake.m.take().ok_or("no model")?), l.vram_bytes);
    let flushes = bar.0.lock().flushes;
    let pasid = {
        let mut hw = RunHw::new(&bar, &bar, l.mc_base, &f, &rt.mem.heap);
        let pasid = vm_over(&rt, &mut hw, &data)?;
        kassert!(hw.refused == 0 && hw.refused_mem == 0, "the VM's stores asked {} registers outside the rule, {} writes outside the heap's objects", hw.refused, hw.refused_mem);
        // Anything but the HDP flush is refused: engine 17's request and acknowledge, and a non-zero flush value.
        let req = f.gc.map_or(f.req, |g| g.0);
        kassert!(!hw.reg_write(req, 1) && hw.reg_read(f.ack).is_none() && !hw.reg_write(f.hdp, 1) && hw.refused == 3, "refused {}", hw.refused);
        kassert!(!hw.mem_write64(l.mc_base - 8, 0) && !hw.mem_write64(l.mc_base + l.vram_bytes, 0), "a store outside VRAM");
        // Inside VRAM a write lands only in a live object: never in what the chain keeps (the firmware's regions,
        // the PSP's window, the rings, the picture), nor in an object given back, nor across an object's end.
        let kept: Vec<u64> = rt.mem.heap.lock().kept().iter().map(|(_, r)| r.start).collect();
        let (h, gone) = object(&rt, "join gone", 1)?;
        kassert!(rt.mem.heap.lock().release(h), "the object given back");
        let at = l.mc_base + data.start;
        kassert!(hw.mem_write64(at, 0) && hw.mem_write(at + P, &[0u8; 8]) && hw.refused_mem == 0, "a write into the data object");
        let before = hw.refused_mem;
        kassert!(!kept.is_empty() && kept.iter().all(|k| !hw.mem_write64(l.mc_base + k, 0) && !hw.mem_write(l.mc_base + k, &[0u8; 4])), "a write into a kept range");
        kassert!(!hw.mem_write64(l.mc_base + gone.start, 0) && !hw.mem_write(at + 2 * P - 4, &[0u8; 8]), "a write into a freed object or past an object's end");
        kassert!(hw.refused_mem == before + 2 * kept.len() as u32 + 2, "{} writes refused", hw.refused_mem - before);
        pasid
    };
    let m = bar.0.into_inner();
    kassert!(m.flushes == flushes + 2, "one HDP flush for the root, one for the map: {} -> {}", flushes, m.flushes);
    let mut card = mc(&c.fake.s, m)?;
    let p = plan(&rt, &card, pasid, &data)?;
    rungs(&mut c, &mut card, &p)?;
    Ok(())
}
ktest::ktest!("gx.rdna4.join.runhw", Safe, runhw);

/// VRAM of `len` bytes, kept only where written (a slice test needs no 16 GiB).
struct Sparse(ksync::SpinLock<alloc::collections::BTreeMap<u64, u8>>, u64);

impl Vram for Sparse {
    fn len(&self) -> u64 {
        self.1
    }
    fn phys(&self) -> u64 {
        0
    }
    fn read64(&self, off: u64) -> Option<u64> {
        let mut b = [0u8; 8];
        self.read(off, &mut b).then(|| u64::from_le_bytes(b))
    }
    fn write64(&self, off: u64, v: u64) -> bool {
        self.write(off, &v.to_le_bytes())
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        let g = self.0.lock();
        let inside = off.checked_add(out.len() as u64).is_some_and(|e| e <= self.1);
        for (i, b) in out.iter_mut().enumerate().filter(|_| inside) {
            *b = g.get(&(off + i as u64)).copied().unwrap_or(0);
        }
        inside
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        let mut g = self.0.lock();
        let inside = off.checked_add(data.len() as u64).is_some_and(|e| e <= self.1);
        for (i, b) in data.iter().enumerate().filter(|_| inside) {
            g.insert(off + i as u64, *b);
        }
        inside
    }
    fn fill(&self, off: u64, len: u64, value: u64) -> bool {
        (0..len / 8).all(|i| self.write64(off + i * 8, value))
    }
    fn drain(&self) {}
}

pub(crate) fn ownerio() -> ktest::TestResult {
    let vram: &'static Sparse = Box::leak(Box::new(Sparse(ksync::SpinLock::named("amdgpu.rdna4.join.sparse", Default::default()), 64 * P)));
    let io = OwnerIo { vram };
    kassert!(io.map(64 * P..65 * P, MemKind::User).is_none() && io.map(P..P, MemKind::Tables).is_none(), "a window past the mapping or empty");
    // A table window and a GEM window over the same mapping: the same bytes, at the slice's offset.
    let t = io.map(4 * P..5 * P, MemKind::Tables).ok_or("the table window")?;
    let u = io.map(2 * P..6 * P, MemKind::User).ok_or("the user window")?;
    kassert!(t.write64(8, 0x1234_5678_9abc_def0) && u.read64(2 * P + 8) == Some(0x1234_5678_9abc_def0) && vram.read64(4 * P + 8) == Some(0x1234_5678_9abc_def0), "slices of one mapping");
    kassert!(!t.write64(P, 1) && t.read64(P - 8).is_some(), "a slice's end");
    // The HDP flush over the registers: 0 into the flush register, the memory size read behind it.
    struct Regs(ksync::SpinLock<Vec<(u32, Option<u32>)>>);
    impl RegIo for Regs {
        fn read32(&self, byte: u32) -> Option<u32> {
            self.0.lock().push((byte, None));
            Some(0)
        }
        fn write32(&self, byte: u32, value: u32) -> bool {
            self.0.lock().push((byte, Some(value)));
            true
        }
    }
    let regs: &'static Regs = Box::leak(Box::new(Regs(ksync::SpinLock::named("amdgpu.rdna4.join.regs", Vec::new()))));
    let hang: &'static crate::rdna4::hang::Hang = Box::leak(Box::new(crate::rdna4::hang::Hang::new()));
    let hdp = RegHdp { regs, hdp: 0x5480, memsize: 0x378c, hang };
    hdp.flush();
    let seen = regs.0.lock().clone();
    kassert!(seen == [(0x5480, Some(0)), (0x378c, None)], "{seen:x?}");
    // A lost card gets no flush: nothing more is written to it (Georg's hang rule).
    hang.lost(0, "test");
    hdp.flush();
    let after = regs.0.lock().clone();
    kassert!(after == seen, "a lost card was flushed: {after:x?}");
    Ok(())
}
ktest::ktest!("gx.rdna4.join.ownerio", Safe, ownerio);

pub(crate) fn boot_look() -> ktest::TestResult {
    let fake = Fake::new(crate::ktests_devs::card_facts(Key::new(0, 4, 0, 0)), model()).ok_or("the measured card did not attach")?;
    let mut c = FakeChip::new(Box::new(fake));
    c.key = Key::new(0, 0x54, 0, 0);
    let r = cardboot::run(&mut c, crate::hw::boot::BOUND_NS);
    kassert!(r.outcome == Outcome::Up(crate::rdna4::cardbootfake::KEPT), "{:?}", r.outcome);
    let first = r.display_before.first().map(String::as_str).unwrap_or("");
    kassert!(first.starts_with("display take-over: ready, OTG0 with HUBP0") && first.contains("inside the firmware's picture"), "{first}");
    // The chain leaves the picture as it found it; only the DMUB's line changes, since wave 46 starts it (held
    // after the secure processor's load before the first stage on the fake, running after the stage `dmub`).
    let dmub = |v: &[String]| v.iter().find(|l| l.starts_with("dmub: ")).cloned().unwrap_or_default();
    let rest = |v: &[String]| v.iter().filter(|l| !l.starts_with("dmub: ")).cloned().collect::<Vec<_>>();
    kassert!(rest(&r.display_after) == rest(&r.display_before), "the chain changed what the display shows:\n{:?}\n{:?}", r.display_before, r.display_after);
    kassert!(dmub(&r.display_before).contains("held, not running") && dmub(&r.display_after).contains("enable 1, soft reset 0: running") && dmub(&r.display_after).contains("DMCUB_SCRATCH0 0x00000083"), "{} / {}", dmub(&r.display_before), dmub(&r.display_after));
    kassert!(!r.lines.iter().any(|l| l.starts_with("display")), "a look line among the chain's");
    let text = cardboot::render(&r);
    kassert!(text.contains("display before the first stage: display take-over: ready"), "{text}");
    // No display register but the DMUB's was written by the start (the model refuses every other one).
    let m = c.fake.m.as_ref().ok_or("no model")?;
    kassert!(m.refused.is_empty(), "{:?}", m.refused);
    Ok(())
}
ktest::ktest!("gx.rdna4.join.boot_look", Safe, boot_look);

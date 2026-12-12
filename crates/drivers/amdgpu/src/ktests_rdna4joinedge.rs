//! Wave 45, the joins' edges (the fixer of IN), on the fake card after RT's start ran the whole chain:
//!
//! - `table_stores`: a page-table store through `vm12::HwTables` over MM's table heap (`vmpool::HeapPool`) lands
//!   only inside a table page the VM holds: not in another object of VRAM, not in a page it gave back, not across a
//!   page's end;
//! - `vm_jobs`: a VM destroyed while its jobs run keeps its tables until the last of them ended (Linux's page tables
//!   are BOs TTM frees only after their fences signalled), and is out of use at once;
//! - `fault_bound`: the fault hook keeps the last `FAULTS_KEPT` faults with the hub's status the reader read, counts
//!   every one, and takes no other entry.

use crate::ktests_rdna4join::{booted, mc, object, runtime, vm_over};
use crate::rdna4::jobih::{FAULTS_KEPT, FaultHook};
use crate::rdna4::ihhooks::IvHook;
use crate::rdna4::vm12::{HwTables, TablePool};
use crate::rdna4::vmhub::{Gone, HubStop};
use crate::rdna4::vmpool::HeapPool;
use crate::gpucore::psp::Hw;
use alloc::format;
use amdgpu_fmt::pte12::{BoFlags, Place};
use amdgpu_fmt::vm12::{Backing, Tables12};
use ktest::kassert;
use rdna4_core::fault12::{self, Fault};
use rdna4_core::hub41::Kind;
use rdna4_core::ih7::Iv;
use rdna4_core::gc12ring as rg;

const P: u64 = 4096;

pub(crate) fn table_stores() -> ktest::TestResult {
    let mut c = booted(0x57)?;
    let rt = runtime(&mut c)?;
    let l = c.fake.s.nb.gart.as_ref().ok_or("no GART")?.l;
    let mut card = mc(&c.fake.s, c.fake.m.take().ok_or("no model")?)?;
    let (_, data) = object(&rt, "join data", 1)?;
    let mut pool = HeapPool::new(rt.mem.heaps.clone());
    let (a, b) = (pool.alloc_table().ok_or("a table")?, pool.alloc_table().ok_or("a second table")?);
    pool.free_table(b);
    kassert!(pool.owns(a, 8) && pool.owns(a + P - 8, 8) && !pool.owns(a + P - 4, 8) && !pool.owns(b, 8), "the pool's pages");
    let v = 0x0123_4567_89ab_cdefu64;
    // (at, entry) and whether the store may land: its own page, another object of VRAM, a page given back, the
    // entry just past its page.
    for (at, index, lands) in [(a, 3, true), (data.start, 0, false), (b, 0, false), (a, (P / 8) as usize, false)] {
        let mc = l.mc(at + index as u64 * 8);
        let mut before = [0u8; 8];
        kassert!(card.mem_read(mc, &mut before), "VRAM at {mc:#x}");
        let mut t = HwTables { hw: &mut card, l, pool: &mut pool, failed: None, writes: 0 };
        t.write(at, index, v);
        let failed = t.failed;
        let mut now = [0u8; 8];
        kassert!(card.mem_read(mc, &mut now), "VRAM at {mc:#x}");
        let wrote = u64::from_le_bytes(now) == v && now != before;
        kassert!((failed.is_none(), wrote) == (lands, lands) && (lands || failed == Some(mc)), "a store at {at:#x}[{index}]: refused {failed:x?}, landed {wrote}");
    }
    Ok(())
}
ktest::ktest!("gx.rdna4.join.table_stores", Safe, table_stores);

pub(crate) fn vm_jobs() -> ktest::TestResult {
    let mut c = booted(0x58)?;
    let rt = runtime(&mut c)?;
    let mut card = mc(&c.fake.s, c.fake.m.take().ok_or("no model")?)?;
    let (_, data) = object(&rt, "join data", 2)?;
    let before = rt.mem.heaps.bytes().table_used;
    let (busy, idle) = (vm_over(&rt, &mut card, &data)?, vm_over(&rt, &mut card, &data)?);
    let mut v = rt.vms.lock();
    let held = rt.mem.heaps.bytes().table_used;
    kassert!(v.job_done(idle) == Err(HubStop::NoJob(idle)), "a job ended that never ran");
    v.job_begin(busy).map_err(|e| format!("{e:?}"))?;
    v.job_begin(busy).map_err(|e| format!("{e:?}"))?;
    kassert!(v.destroy(idle) == Ok(Gone::Now), "a VM without jobs");
    let one = rt.mem.heaps.bytes().table_used;
    kassert!(one < held && one > before, "the idle VM's tables: {before:#x} {one:#x} {held:#x}");
    // Destroyed while two jobs run: out of use at once, its tables stay until the second job ended.
    kassert!(v.destroy(busy) == Ok(Gone::AfterJobs(2)) && v.is_empty() && v.dying() == 1, "the busy VM's destroy");
    let r = v.map(&mut card, busy, 0x2000_0000, P, Backing::Vram(alloc::vec![(data.start, 1)]), Place::Vram { bus_cached: false }, BoFlags::default(), 0);
    kassert!(matches!(r, Err(HubStop::NoVm(p)) if p == busy) && v.job_begin(busy) == Err(HubStop::NoVm(busy)), "a destroyed VM in use: {r:?}");
    kassert!(v.job_done(busy) == Ok(false) && rt.mem.heaps.bytes().table_used == one, "the tables went back with a job running");
    kassert!(v.job_done(busy) == Ok(true) && rt.mem.heaps.bytes().table_used == before && v.dying() == 0, "the tables after the last job");
    kassert!(v.job_done(busy) == Err(HubStop::NoVm(busy)), "the VM after its tables went back");
    Ok(())
}
ktest::ktest!("gx.rdna4.join.vm_jobs", Safe, vm_jobs);

pub(crate) fn fault_bound() -> ktest::TestResult {
    let hook = FaultHook::default();
    let n = FAULTS_KEPT as u32 + 5;
    for i in 0..n {
        let iv = Iv { client_id: fault12::CLIENT_GFX, src_id: fault12::SRC_FAULT, vmid: 7, pasid: 2, src_data: [i, 0, 0, 0], ..Iv::default() };
        hook.take(&iv, Some(&Fault::new(&iv, Kind::Gc, 0x0070_0000 | i)));
    }
    // An entry of another source is none of the hook's, even if handed to it.
    hook.take(&Iv { client_id: rg::CLIENT_GRBM_CP, src_id: rg::SRC_EOP, ..Iv::default() }, None);
    let noted = hook.noted();
    kassert!(hook.count() == u64::from(n) && noted.len() == FAULTS_KEPT, "{} taken, {} kept", hook.count(), noted.len());
    let (first, last) = (noted[0], noted[FAULTS_KEPT - 1]);
    kassert!(first.addr == 5 * P && last.addr == u64::from(n - 1) * P, "the oldest five went first: {:#x}..{:#x}", first.addr, last.addr);
    kassert!(first.status == 0x0070_0005 && last.status == 0x0070_0000 | (n - 1) && first.vmid == 7 && first.pasid == 2, "{first:?}");
    Ok(())
}
ktest::ktest!("gx.rdna4.join.fault_bound", Safe, fault_bound);

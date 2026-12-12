//! Wave 45, item VM: the GFX 12 client VM (`amdgpu_fmt::vm12`) held against Linux's own page-table updates on the
//! RX 9070 XT, every VM of the load trace of 18.11. (tests/data/vm12-load.txt, made by host/gaming-pc/gx-trace-vm.py
//! from plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst; the second test holds the file to the generator).
//!
//! Each of Linux's updates is replayed as the request it was (`update_range` with the pages, the memory and the
//! flags the trace's events show; `update_pdes` where Linux linked), and what BitsOS's update notes is compared
//! with the trace event for event: every `amdgpu_vm_update_ptes` (pages, first address, step, flags with the
//! fragment) and every `amdgpu_vm_set_ptes` (table, entry, address, step, flags, count). Two rules are declared:
//! - the tables' places are the store's, so the replay's store hands out Linux's tables in the order Linux made
//!   them; the order of the writes is compared as it is (BitsOS writes with the CPU what Linux's SDMA jobs wrote);
//! - where a VRAM resource's nodes end is in no event, so the replay fits it: it tries runs on a copy of the VM and
//!   keeps the split whose events equal the trace's (`vram_runs`). The input is fitted to the expected output there,
//!   so a bug in how one update walks several runs could be absorbed by another split; the unit tests of
//!   amdgpu-fmt (tests/vm12.rs) hold several runs against Linux's source instead.
//!
//! What the trace cannot show: it holds no update of scattered system pages (`pages_addr`: every GTT buffer of it
//! is one contiguous run), so that path (`amdgpu_vm_map_gart`, frag 0) is held only against Linux's source; and its
//! 492 grabs all find their VMID idle, so busy VMIDs, the ring's fairness fence and a stale last flush are unit tests
//! (amdgpu-fmt tests/ids12.rs) only.
//!
//! Wave 45, the join of VM and FR: each grab's job is framed as Linux's `amdgpu_ib_schedule` frames it
//! (`amdgpu_fmt::jobframe`, the flush from the grab's `needs_flush`): Linux's rule gives 491 frames with the VM block
//! and its fence (two end-of-pipe entries) and the one job without a flush a frame without (one entry), BitsOS's
//! rule a VM block in every frame.

use amdgpu_fmt::store::TableRead;
use amdgpu_fmt::ids12::{self, Fence, Fences, Grab, VmidMgr12};
use amdgpu_fmt::pte12::{BoFlags, Place};
use amdgpu_fmt::vm12::{Note, Pages, Tables12, Vm12};
use amdgpu_fmt::gfx12::{Gfx12Ring, frame::Gfx12Funcs};
use amdgpu_fmt::jobframe::{self, Ib, RingNow, VmRegs};
use amdgpu_fmt::{pte12, walk12};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::process::{Command, Stdio};

const MC: u64 = 0x80_0000_0000;
const FIXTURE: &str = include_str!("data/vm12-load.txt");

#[derive(Clone, Debug)]
struct Line {
    raw: u64,
    ev: String,
    vm: String,
    f: Vec<u64>,
    words: Vec<String>,
}

fn lines() -> Vec<Line> {
    FIXTURE
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let w: Vec<&str> = l.split(' ').collect();
            let f = w[3..].iter().filter_map(|x| u64::from_str_radix(x, 16).ok()).collect();
            Line { raw: w[0].parse().unwrap(), ev: w[1].into(), vm: w[2].into(), f, words: w[3..].iter().map(|s| s.to_string()).collect() }
        })
        .collect()
}

/// Linux's tables in the order Linux made them, the entries as written, the notes.
#[derive(Clone)]
struct Store {
    next: VecDeque<u64>,
    mem: BTreeMap<u64, Vec<u64>>,
    notes: Vec<Note>,
    freed: Vec<u64>,
}

impl Tables12 for Store {
    fn alloc(&mut self) -> Option<u64> {
        let t = self.next.pop_front()?;
        self.mem.insert(t, vec![0xdead_dead_dead_dead; 512]);
        Some(t)
    }
    fn free(&mut self, table: u64) {
        self.freed.push(table);
    }
    fn write(&mut self, table: u64, index: usize, value: u64) {
        self.mem.get_mut(&table).expect("a table of the store")[index] = value;
    }
    fn note(&mut self, n: Note) {
        self.notes.push(n);
    }
}

impl TableRead for Store {
    fn read(&self, table: u64, index: usize) -> Option<u64> {
        self.mem.get(&table).and_then(|t| t.get(index)).copied()
    }
}

/// The trace's event as the note BitsOS makes for it.
fn want(l: &Line) -> Note {
    match l.ev.as_str() {
        "ptes" => {
            let (start, end, flags, incr, dst) = (l.f[0], l.f[1], l.f[2], l.f[3], l.f[4]);
            let shift = (incr >> 12).trailing_zeros();
            let n = (((end - start) >> shift) as u32).max(1);
            Note::Ptes { start, end, nptes: n.min(32), dst, incr, flags }
        }
        "set" => {
            let pe = l.f[0] - MC;
            Note::Set { table: pe & !0xFFF, index: ((pe & 0xFFF) / 8) as usize, addr: l.f[1], incr: l.f[2] as u32, flags: l.f[3], count: l.f[4] as u32 }
        }
        e => panic!("{e}"),
    }
}

/// The memory of one of Linux's update_range calls, from its update_ptes events.
fn pages_of(group: &[&Line]) -> (u64, u64, u64, Vec<(u64, u64)>, Vec<u64>) {
    let ptes: Vec<&&Line> = group.iter().filter(|l| l.ev == "ptes").collect();
    let flags = ptes[0].f[2] & !pte12::FRAG_MASK;
    let (start, last) = (ptes[0].f[0], ptes[ptes.len() - 1].f[1] - 1);
    let (mut runs, mut sys) = (Vec::<(u64, u64)>::new(), Vec::new());
    for p in &ptes {
        assert_eq!(p.f[2] & !pte12::FRAG_MASK, flags, "raw line {}: one update, one set of flags", p.raw);
        assert!(p.words.len() == 5, "raw line {}: scattered addresses are not in this replay's form", p.raw);
        let (s, e, dst) = (p.f[0], p.f[1], p.f[4]);
        if flags & pte12::SYSTEM != 0 {
            sys.extend((0..e - s).map(|k| dst + k * 4096));
        } else {
            // VRAM: a run continues the one before when its first page lies right behind.
            match runs.last_mut() {
                Some((off, n)) if *off + (*n << 12) == dst => *n += e - s,
                _ => runs.push((dst, e - s)),
            }
        }
    }
    (start, last, flags, runs, sys)
}

struct Replay {
    vm: Option<Vm12>,
    store: Store,
    mapped: BTreeMap<u64, (u64, u64, Vec<u64>)>,
    compared: usize,
}

impl Replay {
    /// Where Linux's VRAM resource had its nodes: the trace shows a node's end only through the fragments Linux
    /// chose, and two nodes may lie back to back. The longest call from each start whose events are exactly the
    /// trace's (tried on a copy) is taken; the runs then go into one update as Linux's did.
    fn vram_runs(&self, group: &[&Line], start: u64, flags: u64, merged: &[(u64, u64)]) -> Vec<(u64, u64)> {
        let wanted: Vec<Note> = group.iter().filter(|l| l.ev == "ptes" || l.ev == "set").map(|l| want(l)).collect();
        let last = group.iter().rev().find(|l| l.ev == "ptes").unwrap().f[1] - 1;
        if self.tries(start, last, flags, merged) == Some(wanted.clone()) {
            return merged.to_vec();
        }
        let ptes: Vec<(usize, u64)> = wanted
            .iter()
            .enumerate()
            .filter_map(|(k, n)| match *n {
                Note::Ptes { end, .. } => Some((k, end)),
                _ => None,
            })
            .collect();
        let dst_at = |pfn: u64| -> u64 {
            let (s, d) = wanted
                .iter()
                .find_map(|n| match *n {
                    Note::Ptes { start: s, end: e, dst, .. } if s <= pfn && pfn < e => Some((s, dst)),
                    _ => None,
                })
                .unwrap();
            d + ((pfn - s) << 12)
        };
        let (mut runs, mut cs, mut from) = (Vec::new(), start, 0usize);
        let mut copy = self.clone_state();
        while cs <= last {
            let mut best = None;
            for &(k, end) in ptes.iter().filter(|p| p.1 > cs) {
                let mut c = copy.clone_state();
                c.store.notes.clear();
                let run = [(dst_at(cs), end - cs)];
                if c.vm.as_mut().unwrap().update_range(&mut c.store, cs, end - 1, flags, Pages::Vram(&run), false, false).is_ok() && c.store.notes[..] == wanted[from..(k + 2).min(wanted.len())] {
                    best = Some((k, end, c));
                }
            }
            let (k, end, c) = best.unwrap_or_else(|| panic!("no run from page {cs:#x} gives Linux's events (update ending at raw line {})", group.last().unwrap().raw));
            runs.push((dst_at(cs), end - cs));
            (cs, from, copy) = (end, k + 2, c);
        }
        runs
    }

    fn clone_state(&self) -> Replay {
        Replay { vm: self.vm.clone(), store: self.store.clone(), mapped: BTreeMap::new(), compared: 0 }
    }

    /// The notes of one update tried on a copy.
    fn tries(&self, start: u64, last: u64, flags: u64, runs: &[(u64, u64)]) -> Option<Vec<Note>> {
        let mut c = self.clone_state();
        c.store.notes.clear();
        c.vm.as_mut().unwrap().update_range(&mut c.store, start, last, flags, Pages::Vram(runs), false, false).ok()?;
        Some(c.store.notes)
    }

    fn check(&mut self, group: &[&Line]) {
        let wanted: Vec<Note> = group.iter().filter(|l| l.ev == "ptes" || l.ev == "set").map(|l| want(l)).collect();
        let got = std::mem::take(&mut self.store.notes);
        for (k, (g, w)) in got.iter().zip(&wanted).enumerate() {
            assert_eq!(g, w, "event {k} of the update ending at raw line {}", group.last().unwrap().raw);
        }
        assert_eq!(got.len(), wanted.len(), "notes of the update ending at raw line {}:\n{:x?}\n{:x?}", group.last().map_or(0, |l| l.raw), got, wanted);
        self.compared += got.len();
    }
}

/// Every fence of the trace's jobs counts as signalled at a later grab: one VM uses VMIDs at all, and the grabs
/// the trace shows never waited.
struct AllDone;

impl Fences for AllDone {
    fn signaled(&self, _: Fence) -> bool {
        true
    }
}

/// The flags `amdgpu_vm_bo_update` gave a mapping, from the ioctl's flags and what the entries show of the buffer:
/// its place (VALID: placed at all, SYSTEM, SNOOPED) and DCC (bit 58). Everything else is `pte12::mapping_flags`'s own.
fn flags_of(vm_flags: u32, seen: u64) -> u64 {
    let place = match (seen & pte12::VALID != 0, seen & pte12::SYSTEM != 0) {
        (false, _) => Place::Cpu,
        (true, true) => Place::Gtt { cached: seen & pte12::SNOOPED != 0 },
        (true, false) => Place::Vram { bus_cached: false },
    };
    pte12::mapping_flags(place, BoFlags { dcc: seen & pte12::DCC != 0, ..BoFlags::default() }, vm_flags)
}

/// The kernel rings as the trace names them: gfx 0, compute 1 to 4.
fn ring_of(name: &str) -> u32 {
    ["gfx_0.0.0", "comp_1.0.0", "comp_1.1.0", "comp_1.0.1", "comp_1.1.1"].iter().position(|n| *n == name).expect("a ring") as u32
}

#[test]
fn every_update_of_linuxs_vms_is_written_as_linux_wrote_it() {
    let all = lines();
    let mut vms: Vec<String> = all.iter().filter(|l| l.ev == "ptes").map(|l| l.vm.clone()).collect();
    vms.dedup();
    vms.sort();
    vms.dedup();
    assert_eq!(vms.len(), 11, "{vms:?}");
    let mut total = 0;
    let (mut grabs, mut linux_rule, mut flagged, mut flushes, mut walked) = (0, 0, 0, 0, 0);
    let (mut framed, mut framed_bits) = ([0u32; 2], 0);
    let (mut mgr, mut bits) = (VmidMgr12::new(ids12::Hub::Gfx), VmidMgr12::new(ids12::Hub::Gfx));
    for vm in &vms {
        let mine: Vec<&Line> = all.iter().filter(|l| &l.vm == vm).collect();
        // Linux's tables in the order Linux made them: each first set of 512 entries from address 0.
        let made: VecDeque<u64> = mine.iter().filter(|l| l.ev == "set" && l.f[1] == 0 && l.f[2] == 0 && l.f[4] == 0x200).map(|l| l.f[0] - MC).collect();
        let mut r = Replay { vm: None, store: Store { next: made, mem: BTreeMap::new(), notes: Vec::new(), freed: Vec::new() }, mapped: BTreeMap::new(), compared: 0 };
        let mut group: Vec<&Line> = Vec::new();
        let mut asked: Option<u32> = None;
        // Linux's `tlb_seq` of an update that needs a flush grows when the SDMA job is submitted
        // (amdgpu_vm_sdma_commit, amdgpu_vm_sdma.c:119-120) and again when it signalled (amdgpu_vm_tlb_seq_cb on its
        // fence, amdgpu_vm.c:1053-1091); BitsOS's once, when the CPU's update returned.
        let (mut linux_seq, mut flush_jobs) = (0u64, std::collections::BTreeSet::new());
        for l in &mine {
            match l.ev.as_str() {
                "set" | "ptes" => group.push(l),
                "update" => asked = Some(l.f[2] as u32),
                "done" => linux_seq += u64::from(flush_jobs.remove(&l.f[0])),
                "flush" => {
                    // amdgpu_vm_flush after the grab: the flush's fence is the VMID's last flush.
                    let ring = ring_of(&l.words[0]);
                    let plan = mgr.plan(l.f[0] as u8, true, 2, &AllDone);
                    assert!(plan.vm_flush && plan.pipeline_sync, "raw line {}", l.raw);
                    mgr.emitted(l.f[0] as u8, plan, 2, Fence { ring, seq: l.raw });
                    flushes += 1;
                }
                "grab" => {
                    // A job of this VM on its ring (gfx 0, compute 1 to 4 as the trace names them).
                    let v = r.vm.as_ref().unwrap();
                    let ring = ring_of(&l.words[0]);
                    let ctx = u64::from_str_radix(vm, 16).unwrap();
                    let job = ids12::Job { vm: ctx, pd: v.pd_addr(), tlb_seq: linux_seq, use_cpu: false, ring, fence: Fence { ring, seq: l.raw }, pasid: 2, reserved: false };
                    // Linux's rule: its tables written by SDMA, a flush only when the VM's sequence grew.
                    let got = mgr.grab(&job, &AllDone);
                    // The ring's name is no number: the fields are id, hub, pd_addr, needs_flush.
                    assert_eq!(got, Grab::Id { vmid: l.f[0] as u8, needs_flush: l.f[3] == 1 }, "raw line {}: Linux's grab", l.raw);
                    assert_eq!((l.f[1], l.f[2]), (0, v.pd_addr()), "raw line {}: the hub and the page-table base", l.raw);
                    // BitsOS's rule: the CPU writes the tables, so every job flushes (amdgpu_ids.c:345 and :371).
                    let mine = ids12::Job { use_cpu: true, tlb_seq: v.tlb_seq(), ..job };
                    assert_eq!(bits.grab(&mine, &AllDone), Grab::Id { vmid: 7, needs_flush: true }, "raw line {}", l.raw);
                    bits.emitted(7, bits.plan(7, true, 2, &AllDone), 2, job.fence);
                    let vm_block = |flush: bool| frame(flush.then_some(v.pd_addr())).vm_seq.is_some();
                    framed[usize::from(vm_block(l.f[3] == 1))] += 1;
                    framed_bits += u32::from(vm_block(true));
                    linux_rule += 1;
                    grabs += 1;
                }
                "job" if l.words[1] == "clear" && r.vm.is_none() => {
                    r.vm = Some(Vm12::new(&mut r.store, 0).expect("the root"));
                    r.check(&group);
                    group.clear();
                }
                "job" if l.words[1] == "clear" => {}
                "job" if l.words[1] == "pdes" => {
                    r.vm.as_mut().unwrap().update_pdes(&mut r.store).expect("the links");
                    r.check(&group);
                    group.clear();
                }
                "job" => {
                    let (start, last, flags, mut runs, sys) = pages_of(&group);
                    let clear = flags & pte12::VALID == 0;
                    if let Some(f) = asked.take() {
                        assert_eq!(flags, flags_of(f, flags), "raw line {}: the flags of a mapping with ioctl flags {f:#x}", l.raw);
                        flagged += 1;
                    }
                    if !clear && flags & pte12::SYSTEM == 0 {
                        runs = r.vram_runs(&group, start, flags, &runs);
                    }
                    let pages = if clear {
                        Pages::None
                    } else if flags & pte12::SYSTEM != 0 {
                        Pages::System(&sys)
                    } else {
                        Pages::Vram(&runs)
                    };
                    let c = r.vm.as_mut().unwrap().update_range(&mut r.store, start, last, flags, pages, clear, false).unwrap_or_else(|e| panic!("raw line {}: {e:?}", l.raw));
                    if c.needs_flush {
                        linux_seq += 1;
                        flush_jobs.insert(l.f[0]);
                    }
                    r.check(&group);
                    group.clear();
                    if clear {
                        r.mapped.retain(|&s, _| s < start || s > last);
                    } else {
                        let each: Vec<u64> = if flags & pte12::SYSTEM != 0 { sys.clone() } else { runs.iter().flat_map(|&(o, n)| (0..n).map(move |k| o + (k << 12))).collect() };
                        r.mapped.insert(start, (last, flags, each));
                    }
                }
                _ => {}
            }
        }
        assert!(group.is_empty(), "{vm}: events after the last job: {group:?}");
        // The walker through the tables as written: the first page of every mapping still standing.
        let v = r.vm.as_ref().unwrap();
        if v.unlinked() == 0 {
            for (&start, (_, flags, each)) in &r.mapped {
                for (k, &want) in each.iter().enumerate() {
                    let va = ((start + k as u64) << 12) + 0x123;
                    let t = walk12::walk(&r.store, v.pd_addr(), 0, va).unwrap_or_else(|m| panic!("{vm}: {va:#x}: {m:?}"));
                    assert_eq!((t.addr, t.system), (want + 0x123, flags & pte12::SYSTEM != 0), "{vm}: {va:#x}");
                    walked += 1;
                }
            }
        }
        total += r.compared;
    }
    // Every update_ptes and set_ptes event of the trace (1251 + 1345), the flags of every bo_update, every grab.
    assert_eq!(total, 1251 + 1345);
    assert_eq!((flagged, grabs, linux_rule, flushes), (533, 492, 492, 491));
    assert_eq!((framed, framed_bits), ([1, 491], 492), "frames without and with the VM block, Linux's rule; BitsOS's");
    assert!(walked > 10_000, "{walked} pages walked");
}

/// A job of VMID 7 on gfx_0.0.0 (engine 0; the registers' numbers are the frame's business, not this test's).
fn frame(flush: Option<u64>) -> jobframe::Frame {
    let vm = VmRegs { ctx0_base_lo: 0x100, ctx0_base_hi: 0x101, eng0_req: 0x200, eng0_ack: 0x220, inv_eng: 0, ih_vmid0_lut: 0x10A0, req: |v| 1 << v };
    let f = Gfx12Funcs { ring: Gfx12Ring::Gfx, hdp_req: 0x30, hdp_done: 0x31, hdp_bit: 1, vm };
    let ibs = [Ib { addr: 0x1_0000_0000, len_dw: 8 }];
    let job = jobframe::Job { vmid: 7, vm: true, ibs: &ibs, ctx: 1, explicit_sync: false, flush, pasid: None, cleaner: false, mem_sync: false, secure: false, user_fence: None };
    jobframe::schedule(&f, &RingNow { wptr: 0, sync_seq: 0, current_ctx: 1, fence_addr: 0x8000, cond_exe_addr: 0x8008 }, &job).expect("the frame")
}

#[test]
fn the_fixture_is_the_generators_from_the_trace() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().expect("the repository root");
    let script = root.join("host/gaming-pc/gx-trace-vm.py");
    let trace = root.join("plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst");
    Command::new("zstd").arg("-V").stdout(Stdio::null()).stderr(Stdio::null()).status().expect("zstd missing (install zstd)");
    let fresh = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("vm12-load.txt");
    let out = Command::new("python3").arg(&script).arg(&trace).arg(&fresh).stdin(Stdio::null()).output().expect("python3 missing (install python3)");
    assert!(out.status.success(), "the generator failed:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let fresh = std::fs::read_to_string(&fresh).expect("the fresh fixture");
    assert!(fresh == FIXTURE, "tests/data/vm12-load.txt is stale: run python3 host/gaming-pc/gx-trace-vm.py plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst crates/drivers/amdgpu/tests/data/vm12-load.txt");
    assert!(!FIXTURE.contains("/home/"));
}

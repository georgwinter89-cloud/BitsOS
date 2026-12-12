//! Wave 45 in the kernel: one client VM of the RX 9070 XT on the model after the whole chain (`rdna4::vm12`,
//! `rdna4::fakevm12`), under the kernel's heap and stack: its tables written by the CPU at MC addresses, VMID 7
//! given its base, flushed and its PASID mapped as a ring does it, an SDMA IB in VMID 7 that fills a VRAM page
//! through the tables, and a write the tables do not allow raised as a fault with the VMID. QEMU has no RX 9070 XT:
//! the model stands in for it. Nothing of the boot reaches the client VM yet (plan/CONTRACTS.md section 7a).

use crate::attach::Gop;
use crate::devs::Key;
use crate::gpucore::psp::{Hw, Timeouts};
use crate::rdna4::fakecard::FakeCard;
use crate::rdna4::fakefiles::{PICTURE, Stick, model};
use crate::rdna4::fakemodel::Model;
use crate::rdna4::fakesdmaeng::Behind;
use crate::rdna4::fakevm12::{Hit, Who, Why};
use crate::rdna4::gart12;
use crate::rdna4::guard::Mc;
use crate::rdna4::host::Host;
use crate::rdna4::nbregs::NbRegs;
use crate::rdna4::regs14::Regs14;
use crate::rdna4::sdmaq::lay;
use crate::rdna4::stage::{self, Ctx, Opts, Session, Stage};
use crate::rdna4::vm12::{Bump, CardVm, HwTables};
use crate::rdna4::Card;
use alloc::boxed::Box;
use alloc::vec::Vec;
use amdgpu_fmt::pte12::{BoFlags, Place, uapi};
use amdgpu_fmt::vm12::Backing;
use amdgpu_fmt::{sdma as pkt, sdma7 as pkt7};
use ktest::kassert;
use rdna4_core::card::CARD_A;
use rdna4_core::hub41::{self, Kind};
use rdna4_core::sdma7;
use rdna4_core::vmid12::{self, RingOp};

const VA: u64 = 0x1_0000_0000;

/// The whole chain on the cold model, the copy engines included.
fn chain(c: &Ctx, s: &mut Session) -> Result<Model, &'static str> {
    let mut m = model();
    let mut stick = Stick::full();
    for &st in Stage::CHAIN.iter() {
        let (d, back) = stage::run(s, Opts { stage: st }, c, m, &mut stick);
        m = back;
        if !d.pass {
            return Err("the chain did not pass on the model");
        }
    }
    Ok(m)
}

/// A ring's writes and waits applied to the model as its packets would (the frames are item FR's).
fn ring(m: &mut Model, n: &NbRegs, ops: &[RingOp]) -> bool {
    let d = |r| n.byte(r).map_or(u32::MAX, |b| b / 4);
    ops.iter().all(|op| match *op {
        RingOp::Write { reg, value } => m.vm_ring_write(Who::GFX, d(reg), value) == Some(true),
        RingOp::Wait { reg, value, mask } => m.vm_ring_read(d(reg)).is_some_and(|v| v & mask == value),
        RingOp::WriteWait { req, ack, value, mask } => m.vm_ring_write(Who::GFX, d(req), value) == Some(true) && m.vm_ring_read(d(ack)).is_some_and(|v| v & mask == mask),
    })
}

/// One submission on engine 0's ring, as the driver makes it.
fn push(m: &mut Model, s: &Session, words: &[u32]) -> Result<bool, &'static str> {
    let up = s.sdma.up.as_ref().ok_or("the engines are not up")?;
    let at = m.sdma.e[0].wptr;
    let mut all = words.to_vec();
    all.resize(words.len().next_multiple_of(16), pkt::NOP);
    let bytes: Vec<u8> = all.iter().flat_map(|d| d.to_le_bytes()).collect();
    let new = at + bytes.len() as u64;
    Ok(m.sys_write(up.place.sys + lay::ring(0) + at % u64::from(sdma7::RING_BYTES), &bytes)
        && m.sys_write(up.place.slot_sys(up.q[0].slots.wptr), &new.to_le_bytes())
        && m.doorbell_write64(sdma7::doorbell_dw(0), new))
}

fn client_vm() -> ktest::TestResult {
    let (card, _) = Card::attach(crate::ktests_devs::card_facts(Key::new(0, 4, 0, 0)), FakeCard::measured());
    let facts = card.facts;
    let att = card.state.map_err(|_| "the measured card did not attach")?;
    let c = Ctx { index: 0, display: true, facts: &facts, att: &att, gop: Some(Gop { phys: CARD_A.bar0_base, bytes: PICTURE }), inherited: None, t: Timeouts::LINUX };
    let mut s = Box::new(Session::default());
    let m = chain(&c, &mut s)?;
    let n = Regs14::from(&att.discovery).and_then(|r| NbRegs::from(&att.discovery, &r)).ok_or("the table does not name the registers")?;
    let f = s.flush_regs(&n).ok_or("no flush registers")?;
    let l = s.nb.gart.as_ref().ok_or("no GART")?.l;
    let bump = s.bump.as_mut().ok_or("no VRAM manager")?;
    let mut pool = Bump::new(bump.take("vm tables", 1 << 20, 1 << 21).map_err(|_| "no VRAM for tables")?);
    let data = bump.take("vm data", 2 << 20, 2 << 20).map_err(|_| "no VRAM for data")?.start;
    let mut card = Box::new(Mc { hw: m, base: l.vram_start, bytes: l.vram_bytes });
    let rw = uapi::PAGE_READABLE | uapi::PAGE_WRITEABLE;
    let vm = {
        let mut t = HwTables { hw: &mut *card, l, pool: &mut pool, failed: None, writes: 0 };
        let mut vm = CardVm::new(&mut t, &f, 2).map_err(|_| "the root")?;
        let vram = Place::Vram { bus_cached: false };
        vm.map(&mut t, &f, VA, 16 << 12, Backing::Vram(alloc::vec![(data, 16)]), vram, BoFlags::default(), rw | uapi::PAGE_EXECUTABLE).map_err(|_| "the map")?;
        vm.map(&mut t, &f, VA + (16 << 12), 4096, Backing::Vram(alloc::vec![(data + (16 << 12), 1)]), vram, BoFlags::default(), uapi::PAGE_READABLE).map_err(|_| "the read-only map")?;
        vm
    };
    // Two IBs in the mapped VRAM: a fill, and a write into the read-only page.
    let (mut fill, mut write) = (Vec::new(), Vec::new());
    pkt7::const_fill(&mut fill, VA + 0x2000, 0x5A5A_5A5A, 128).map_err(|_| "fill")?;
    pkt::write_linear(&mut write, VA + (16 << 12), &[1]).map_err(|_| "write")?;
    for (at, ib) in [(0x8000, &fill), (0x9000, &write)] {
        let bytes: Vec<u8> = ib.iter().flat_map(|d| d.to_le_bytes()).collect();
        kassert!(card.mem_write(l.mc(data + at), &bytes), "an IB into VRAM");
    }
    kassert!(gart12::flush_hdp(&mut *card, &f).is_ok(), "the HDP flush after the IBs");
    let mut m = card.hw;
    kassert!(ring(&mut m, &n, &vmid12::ring_vm_flush(&hub41::GC, 7, vm.pd_addr(), 0)) && ring(&mut m, &n, &[vmid12::pasid_mapping(Kind::Gc, 7, 2)]), "VMID 7's flush: {:?}", m.refused);
    kassert!(m.vm_hit(7, VA + 0x2010, true, false) == Ok(Hit::Mem(Behind::Vram(data + 0x2010))), "the walk through the tables");
    kassert!(m.vm_hit(7, VA + (16 << 12), true, false) == Err(Why::NotWriteable), "a write to the read-only page");
    let mut words = Vec::new();
    pkt::indirect(&mut words, 7, VA + 0x8000, fill.len() as u32, 0).map_err(|_| "ib")?;
    kassert!(push(&mut m, &s, &words)?, "the fill: {:?}", m.refused);
    let mut got = [0u8; 128];
    kassert!(m.mem_read(data + 0x2000, &mut got) && got.iter().all(|b| *b == 0x5A) && m.sdma.e[0].halted.is_none(), "the fill in VMID 7: {:?}", m.sdma.e[0].halted);
    words.clear();
    pkt::indirect(&mut words, 7, VA + 0x9000, write.len() as u32, 0).map_err(|_| "ib")?;
    kassert!(push(&mut m, &s, &words)?, "the write");
    let halted = m.sdma.e[0].halted.clone().unwrap_or_default();
    kassert!(halted.contains("vmid: 7") && m.faults_open()[0], "the write to a read-only page: {halted}");
    Ok(())
}
ktest::ktest!("gx.rdna4.vm.client", Safe, client_vm);

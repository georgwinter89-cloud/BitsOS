//! Wave 46 (GD) on the fake card: FW_VERSION's whole table against Linux's `amdgpu_firmware_info` of 18.11., and
//! what the backend refuses: facts of a chain that did not come through, BAR0 pages outside every object a client
//! may reach, system pages for a VRAM object, a lost card's registers and SMU, and a proof that does not get
//! everything back. The metrics cache of the sensors (Linux's 1 ms).

use crate::ktests_hw::KMem;
use crate::ktests_rdna4gd::{P, file, info, rig};
use crate::ktests_rdna4join::booted;
use crate::rdna4::cardcheck;
use crate::rdna4::cardgpu::{METRICS_CACHE_NS, cached_metrics};
use crate::rdna4::cardinfo;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use amdgpu_fmt::walk12::Miss;
use core::cell::Cell;
use drm::device;
use drm::dma_buf::Exporter;
use mm::device::Aperture;
use drm::gpu::{BoPlace, GpuDevice, GpuVm, PtOp, Register, Sensor};
use drm::uapi::*;
use ksync::SpinLock;
use ktest::kassert;
use linux::errno::{EFAULT, EINVAL};
use rdna4_core::metrics14::Metrics;

const V: u64 = 1 << 34;
const RW: u32 = AMDGPU_VM_PAGE_READABLE | AMDGPU_VM_PAGE_WRITEABLE;

/// Linux's FW_VERSION answers on this card (plan/hw/gaming-pc-gpu-2026-11-18/amdgpu_firmware_info.txt: the debugfs
/// file prints `amdgpu_firmware_info`, the function INFO answers with): (label, fw_type, index, feature, version).
fn linux_firmware() -> Vec<(String, u32, u32, u32, u32)> {
    const LINUX: &str = include_str!("../../../../plan/hw/gaming-pc-gpu-2026-11-18/amdgpu_firmware_info.txt");
    let num = |t: &str| {
        let t = t.trim().trim_end_matches(',');
        t.strip_prefix("0x").map_or_else(|| t.parse().ok(), |h| u32::from_str_radix(h, 16).ok())
    };
    LINUX
        .lines()
        .filter_map(|l| {
            let (label, rest) = l.split_once(" feature version: ")?;
            let feature = num(rest.split_whitespace().next()?)?;
            let ver = num(&rest.split_once("firmware version: ")?.1[..10])?;
            let (ty, index) = fw_type(label)?;
            Some((String::from(label), ty, index, feature, ver))
        })
        .collect()
}

/// The debugfs label's query (amdgpu_kms.c's `amdgpu_debugfs_firmware_info_show`; the TA rows in the order of
/// `ta_fw_type`, XGMI = 2 to SECUREDISPLAY = 7).
fn fw_type(label: &str) -> Option<(u32, u32)> {
    Some(match label {
        "VCE" => (AMDGPU_INFO_FW_VCE, 0),
        "UVD" => (AMDGPU_INFO_FW_UVD, 0),
        "MC" => (AMDGPU_INFO_FW_GMC, 0),
        "ME" => (AMDGPU_INFO_FW_GFX_ME, 0),
        "PFP" => (AMDGPU_INFO_FW_GFX_PFP, 0),
        "CE" => (AMDGPU_INFO_FW_GFX_CE, 0),
        "RLC" => (AMDGPU_INFO_FW_GFX_RLC, 0),
        "RLC SRLC" => (AMDGPU_INFO_FW_GFX_RLC_RESTORE_LIST_CNTL, 0),
        "RLC SRLG" => (AMDGPU_INFO_FW_GFX_RLC_RESTORE_LIST_GPM_MEM, 0),
        "RLC SRLS" => (AMDGPU_INFO_FW_GFX_RLC_RESTORE_LIST_SRM_MEM, 0),
        "RLCP" => (AMDGPU_INFO_FW_GFX_RLCP, 0),
        "RLCV" => (AMDGPU_INFO_FW_GFX_RLCV, 0),
        "MEC" => (AMDGPU_INFO_FW_GFX_MEC, 0),
        "IMU" => (AMDGPU_INFO_FW_IMU, 0),
        "SOS" => (AMDGPU_INFO_FW_SOS, 0),
        "ASD" => (AMDGPU_INFO_FW_ASD, 0),
        "TA XGMI" => (AMDGPU_INFO_FW_TA, 2),
        "TA RAS" => (AMDGPU_INFO_FW_TA, 3),
        "TA HDCP" => (AMDGPU_INFO_FW_TA, 4),
        "TA DTM" => (AMDGPU_INFO_FW_TA, 5),
        "TA RAP" => (AMDGPU_INFO_FW_TA, 6),
        "TA SECUREDISPLAY" => (AMDGPU_INFO_FW_TA, 7),
        "SMC" => (AMDGPU_INFO_FW_SMC, 0),
        "SDMA0" => (AMDGPU_INFO_FW_SDMA, 0),
        "SDMA1" => (AMDGPU_INFO_FW_SDMA, 1),
        "VCN" => (AMDGPU_INFO_FW_VCN, 0),
        "DMCU" => (AMDGPU_INFO_FW_DMCU, 0),
        "DMCUB" => (AMDGPU_INFO_FW_DMCUB, 0),
        "TOC" => (AMDGPU_INFO_FW_TOC, 0),
        "MES_KIQ" => (AMDGPU_INFO_FW_MES_KIQ, 0),
        "MES" => (AMDGPU_INFO_FW_MES, 0),
        "VPE" => (AMDGPU_INFO_FW_VPE, 0),
        _ => return None,
    })
}

/// What BitsOS answers differently, declared: the secure processor's own files (spec section 7 `info-fw-psp`), and
/// SDMA's feature version, which the fake's file leaves 0 (the card's file carries Linux's 0x40798e96; from 20 on the
/// `sdma` stage frames a counted NOP, which the fake's stage tests do not hold).
fn declared(label: &str, feature: u32, ver: u32) -> (u32, u32) {
    match label {
        "SOS" | "ASD" | "TA RAS" | "TA HDCP" | "TA DTM" => (0, 0),
        "SDMA0" | "SDMA1" => (0, ver),
        _ => (feature, ver),
    }
}

/// Every FW_VERSION query of Linux's table answers through INFO what Linux answered (the declared rows apart), and
/// the backend has no row Linux lacks but the two its debugfs prints only with their files: MEC2 (index 1, Linux's
/// `mec2_fw_version`) and CAP (`psp.cap_fw_version`), both 0/0 on this card.
#[inline(never)]
pub(crate) fn fw_table() -> ktest::TestResult {
    let r = rig(0x68)?;
    let (dev, f) = file(&r)?;
    let res = fw_checks(&r, &f);
    drop(f);
    device::unregister(&dev);
    res
}

fn fw_checks(r: &crate::ktests_rdna4gd::Rig, f: &drm::node::OpenDrm) -> ktest::TestResult {
    let m = KMem::new();
    let linux = linux_firmware();
    kassert!(linux.len() == 32, "{} rows of Linux's table", linux.len());
    for (label, ty, index, feature, ver) in &linux {
        let got = info(f, &m, AMDGPU_INFO_FW_VERSION, [*ty, 0, *index, 0], 8).map_err(|e| format!("{label}: errno {e}"))?;
        let got = (u32::from_le_bytes([got[4], got[5], got[6], got[7]]), u32::from_le_bytes([got[0], got[1], got[2], got[3]]));
        let want = declared(label, *feature, *ver);
        kassert!(got == want, "{label}: feature {:#x} version {:#x}, Linux {feature:#x} {ver:#x}, want {:#x} {:#x}", got.0, got.1, want.0, want.1);
    }
    for (what, ty, index) in [("MEC2", AMDGPU_INFO_FW_GFX_MEC, 1), ("CAP", AMDGPU_INFO_FW_CAP, 0)] {
        let x = r.gpu.firmware(ty, index).map(|x| (x.feature, x.ver));
        kassert!(x == Some((0, 0)), "{what}: {x:?}");
    }
    let rows = r.gpu.facts().chip.firmware.len();
    kassert!(rows == linux.len() + 2, "{rows} rows of the backend's table");
    kassert!(info(f, &m, AMDGPU_INFO_FW_VERSION, [AMDGPU_INFO_FW_SDMA, 0, 2, 0], 8) == Err(EINVAL), "a third SDMA");
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.fw_table", Safe, fw_table);

/// `cardinfo::facts` of a chain that did not come through, or of another card, is Err in plain words.
#[inline(never)]
pub(crate) fn facts_refused() -> ktest::TestResult {
    let mut c = booted(0x69)?;
    let ok = |c: &crate::rdna4::cardbootfake::FakeChip| cardinfo::facts(&c.fake.s, &c.fake.att, &c.fake.facts).map(|_| ());
    ok(&c)?;
    let refused = |what: &str, want: &str, c: &crate::rdna4::cardbootfake::FakeChip| -> ktest::TestResult {
        let e = ok(c).err().ok_or_else(|| format!("{what}: facts came"))?;
        kassert!(e.contains(want), "{what}: {e}");
        Ok(())
    };
    c.fake.s.pmfw.passed = false;
    refused("pmfw not passed", "power controller's start did not pass", &c)?;
    c.fake.s.pmfw.passed = true;
    let learned = c.fake.s.cp.learned.take();
    refused("gccp learned nothing", "gccp did not learn", &c)?;
    c.fake.s.cp.learned = learned;
    let boot = c.fake.s.gc.boot.take();
    refused("no GB_ADDR_CONFIG", "gcboot did not read", &c)?;
    c.fake.s.gc.boot = boot;
    let rev = c.fake.att.rev_id.take();
    refused("no STRAP0", "revision (STRAP0)", &c)?;
    c.fake.att.rev_id = rev;
    let device = c.fake.facts.device;
    c.fake.facts.device = 0x7551;
    refused("another device", "is not the profile's", &c)?;
    c.fake.facts.device = device;
    let dpm = core::mem::take(&mut c.fake.s.pmfw.facts.dpm);
    refused("no DPM levels", "gave no", &c)?;
    c.fake.s.pmfw.facts.dpm = dpm;
    ok(&c)
}
ktest::ktest!("gx.rdna4.gd.facts_refused", Safe, facts_refused);

/// A buffer of another exporter at the pages given (no CPU view).
struct Pages(Vec<u64>);

impl Exporter for Pages {
    fn name(&self) -> &'static str {
        "gd-pages"
    }
    fn size(&self) -> u64 {
        self.0.len() as u64 * P
    }
    fn aperture(&self) -> Option<Aperture> {
        None
    }
    fn page_phys(&self, page: u64) -> Option<u64> {
        self.0.get(usize::try_from(page).ok()?).copied()
    }
    fn read(&self, _off: u64, _out: &mut [u8]) -> bool {
        false
    }
    fn write(&self, _off: u64, _data: &[u8]) -> bool {
        false
    }
}

fn hole(vm: &crate::rdna4::cardvm::CardGpuVm, at: u64) -> bool {
    matches!(vm.walk(at), Some((Err(Miss::InvalidPte(_) | Miss::InvalidPde(_)), _)))
}

/// BAR0 pages map as VRAM only inside a live GEM object, a kernel object of the heap or the firmware's picture: a
/// table page, free VRAM, a freed object's pages and a run past an object's end answer EFAULT and write nothing;
/// system pages for a VRAM object answer EINVAL.
#[inline(never)]
pub(crate) fn vram_refused() -> ktest::TestResult {
    let r = rig(0x6a)?;
    let vm = r.gpu.new_vm(3).map_err(|e| format!("VM: errno {e}"))?;
    let mem = &r.gpu.io().rt.mem;
    let base = mem.heaps.carve.phys_base();
    let owner = mm::dma_pages::PinOwner::new(50);
    let live = r.gpu.bo_memory(BoPlace::Vram, 4, 1, false, &owner).map_err(|e| format!("VRAM: errno {e}"))?;
    let gone = r.gpu.bo_memory(BoPlace::Vram, 4, 1, false, &owner).map_err(|e| format!("VRAM: errno {e}"))?;
    let gone_at = gone.page_phys(0).ok_or("no frame")?;
    drop(gone);
    let table = table_phys(&r, &vm)?;
    // Free pages of the GEM heap's slab (an object of the card's heap, but no client's).
    let free = live.page_phys(0).ok_or("no frame")? + 64 * P;
    kassert!(!mem.heaps.user_holds(&(free - base..free - base + 2 * P)), "the slab's free pages are taken");
    let taken = mem.heap.lock().taken.first().map(|(_, x)| x.start).ok_or("the chain took no range")?;
    let past = live.page_phys(2).ok_or("no frame")?;
    let cases: [(&str, Vec<u64>); 5] = [
        ("a table page", alloc::vec![table]),
        ("a range the chain took", alloc::vec![base + taken]),
        ("free pages of a GEM slab", (0..2).map(|k| free + k * P).collect()),
        ("a freed object", (0..4).map(|k| gone_at + k * P).collect()),
        ("past an object's end", (0..4).map(|k| past + k * P).collect()),
    ];
    for (what, pages) in cases {
        let n = pages.len() as u64;
        let op = PtOp::Map { va: V, pages: n, mem: Arc::new(Pages(pages)), first: 0, place: Some(BoPlace::Gtt), uswc: false, flags: RW, bo_flags: 0 };
        let u = vm.update(core::slice::from_ref(&op));
        kassert!(u.error == Some(EFAULT) && (0..n).all(|k| hole(&vm, V + k * P)), "{what}: {:?}", u.error);
    }
    let own = PtOp::Map { va: V, pages: 4, mem: live.clone(), first: 0, place: Some(BoPlace::Vram), uswc: false, flags: RW, bo_flags: 0 };
    kassert!(vm.update(core::slice::from_ref(&own)).error.is_none() && !hole(&vm, V), "the live object");
    let picture = mem.heap.lock().kept().iter().find(|(k, _)| *k == crate::rdna4::vram::Kept::Picture).map(|(_, x)| x.clone());
    let picture = picture.ok_or("the fake card has no firmware picture")?;
    let pic = PtOp::Map { va: V + (4 << 20), pages: 2, mem: Arc::new(Pages(alloc::vec![base + picture.start, base + picture.start + P])), first: 0, place: Some(BoPlace::Gtt), uswc: false, flags: RW, bo_flags: 0 };
    kassert!(vm.update(core::slice::from_ref(&pic)).error.is_none() && !hole(&vm, V + (4 << 20)), "the firmware's picture");
    let gtt = r.gpu.bo_memory(BoPlace::Gtt, 2, 1, false, &owner).map_err(|e| format!("GTT: errno {e}"))?;
    let at = V + (8 << 20);
    let sys = PtOp::Map { va: at, pages: 2, mem: gtt, first: 0, place: Some(BoPlace::Vram), uswc: false, flags: RW, bo_flags: 0 };
    let u = vm.update(core::slice::from_ref(&sys));
    kassert!(u.error == Some(EINVAL) && hole(&vm, at) && hole(&vm, at + P), "system pages for a VRAM object: {:?}", u.error);
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.vram_refused", Safe, vram_refused);

/// The BAR0 address of the VM's root table (a page of the table heap): the PDE names its VRAM offset (on this card
/// Linux's `vram_base_offset` + offset is the offset).
fn table_phys(r: &crate::ktests_rdna4gd::Rig, vm: &crate::rdna4::cardvm::CardGpuVm) -> Result<u64, String> {
    let off = vm.pd_addr().ok_or("no directory")? & 0x0000_ffff_ffff_f000;
    Ok(r.gpu.io().rt.mem.heaps.carve.phys_base() + off)
}

/// A lost card is neither read nor asked: its listed registers answer EINVAL, GB_ADDR_CONFIG its cached value, the
/// clock counter the kernel's clock, the table's sensors and the sampler nothing, and no metrics transfer goes out.
#[inline(never)]
pub(crate) fn lost_quiet() -> ktest::TestResult {
    let r = rig(0x6b)?;
    let listed = drm::profile_9070xt::RADEON_9070XT.registers.iter().find(|x| !x.indexed && x.offset != drm::profile_9070xt::GB_ADDR_CONFIG).ok_or("no listed register")?;
    let gb = Register { offset: drm::profile_9070xt::GB_ADDR_CONFIG, indexed: false };
    kassert!(r.gpu.read_register(listed, None, None).is_some(), "the listed register {:#x} before the hang", listed.offset);
    kassert!(r.gpu.sensor(Sensor::GpuTemp).is_some(), "the temperature before the hang");
    kassert!(r.bars.hang.lost(0, "test"), "the hang flag");
    let transfers = r.bars.lend(|m| m.pmfw.thm.transfers)?;
    kassert!(r.gpu.read_register(listed, None, None).is_none(), "a lost card's register {:#x} was read", listed.offset);
    kassert!(r.gpu.read_register(&gb, None, None) == Some(r.gpu.facts().chip.gb_addr_config), "GB_ADDR_CONFIG's cached value");
    // The kernel's clock (0 on the host, which has none for the drm crate).
    let (a, b) = (r.gpu.gpu_clock_counter(), r.gpu.gpu_clock_counter());
    kassert!(b >= a, "the clock counter of a lost card went back: {a}, {b}");
    kassert!(r.gpu.sensor(Sensor::GpuTemp).is_none() && r.gpu.sensor(Sensor::GfxSclk).is_none() && r.gpu.pm_sample().is_none(), "a lost card's table sensors answered");
    kassert!(r.gpu.sensor(Sensor::PeakPstateSclk) == Some(r.gpu.facts().pstates.gfx_peak), "the pstates need no table");
    let after = r.bars.lend(|m| m.pmfw.thm.transfers)?;
    kassert!(after == transfers, "a lost card's SMU was asked: {transfers} then {after} transfers");
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.lost_quiet", Safe, lost_quiet);

/// Wave 50: INFO's register read holds GFXOFF off (`CardPm::awake`, Linux's amdgpu_kms.c:911-923): with GFXOFF
/// allowed on the model, the read sends DisallowGfxOff first and reaches no powered-down block; a Disallow that
/// fails gives EINVAL and reads nothing.
#[inline(never)]
pub(crate) fn info_holds_gfxoff() -> ktest::TestResult {
    let r = rig(0x6d)?;
    let g = r.c.fake.s.late.gfxoff_if_made().cloned().ok_or("the late stage did not run in the rig's boot")?;
    let listed = drm::profile_9070xt::RADEON_9070XT.registers.iter().find(|x| !x.indexed && x.offset != drm::profile_9070xt::GB_ADDR_CONFIG).ok_or("no listed register")?;
    r.bars.lend(|m| {
        let regs = m.regs.clone();
        let t = crate::gpucore::psp::Hw::now_us(m) + crate::gfxoff::DELAY_US;
        g.allow_locked(m, &regs, t)
    })?;
    kassert!(g.asleep() && r.bars.lend(|m| m.late.allowed)?, "GFXOFF allowed on the model: {}", g.describe());
    kassert!(r.gpu.read_register(listed, None, None).is_some(), "INFO's read of {:#x} while GFXOFF was allowed", listed.offset);
    let (refused, disallows) = r.bars.lend(|m| (m.late.asleep_refused, m.late.disallows))?;
    kassert!(refused == 0 && disallows == 1 && !g.asleep() && g.report().requests == 0, "refused {refused}, disallows {disallows}: {}", g.describe());
    // Allowed again, and the Disallow refused: the read answers EINVAL and reaches nothing of GC.
    r.bars.lend(|m| {
        let regs = m.regs.clone();
        let t = crate::gpucore::psp::Hw::now_us(m) + crate::gfxoff::DELAY_US;
        g.allow_locked(m, &regs, t);
        m.pmfw.answer_with = Some((rdna4_core::smu14::msg::DISALLOW_GFXOFF, 0xFF));
    })?;
    kassert!(g.asleep(), "allowed again: {}", g.describe());
    kassert!(r.gpu.read_register(listed, None, None).is_none(), "a read with the block perhaps asleep");
    kassert!(r.bars.lend(|m| m.late.asleep_refused)? == 0 && g.off(), "{}", g.describe());
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.info_holds_gfxoff", Safe, info_holds_gfxoff);

/// The metrics cache: a read serves the next ones for 1 ms, a failed read is not kept, no clock means no cache.
#[inline(never)]
pub(crate) fn metrics_cache() -> ktest::TestResult {
    let cache = SpinLock::named("amdgpu.rdna4.gd.cache", None);
    let reads = Cell::new(0u32);
    let read = |ok: bool| {
        reads.set(reads.get() + 1);
        if ok { Ok(Metrics { uclk_now: reads.get(), ..Metrics::default() }) } else { Err(String::from("no answer")) }
    };
    let t = 5_000_000_000;
    kassert!(cached_metrics(&cache, Some(t), || read(false)).is_err() && cache.lock().is_none(), "a failed read was kept");
    let first = cached_metrics(&cache, Some(t), || read(true))?;
    let again = cached_metrics(&cache, Some(t + METRICS_CACHE_NS - 1), || read(true))?;
    kassert!(again == first && reads.get() == 2, "within 1 ms: {} reads", reads.get());
    let later = cached_metrics(&cache, Some(t + METRICS_CACHE_NS), || read(true))?;
    kassert!(later.uclk_now == 3 && reads.get() == 3, "after 1 ms: {later:?}");
    let _ = cached_metrics(&cache, None, || read(true))?;
    let _ = cached_metrics(&cache, None, || read(true))?;
    kassert!(reads.get() == 5, "without a clock every call reads: {}", reads.get());
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.metrics_cache", Safe, metrics_cache);

/// The proof's give-back: an object of VRAM or GTT, or a VM, that stays behind makes it Err naming what it saw.
#[inline(never)]
pub(crate) fn proof_leaks() -> ktest::TestResult {
    let r = rig(0x6c)?;
    let owner = mm::dma_pages::PinOwner::new(50);
    for what in ["VRAM", "GTT", "VM"] {
        let mut kept: Vec<Arc<dyn Exporter>> = Vec::new();
        let mut vms: Vec<Arc<dyn GpuVm>> = Vec::new();
        let e = cardcheck::given_back(&r.gpu, |g| {
            match what {
                "VRAM" => kept.push(g.bo_memory(BoPlace::Vram, 1, 1, false, &owner).map_err(|e| format!("errno {e}"))?),
                "GTT" => kept.push(g.bo_memory(BoPlace::Gtt, 1, 1, false, &owner).map_err(|e| format!("errno {e}"))?),
                _ => vms.push(g.vm_create(4).map_err(|e| format!("errno {e}"))?),
            }
            Ok(Vec::new())
        });
        let e = e.err().ok_or_else(|| format!("{what} kept: the proof passed"))?;
        kassert!(e.contains("not everything came back") && kept.len() + vms.len() == 1, "{what}: {e}");
    }
    cardcheck::given_back(&r.gpu, |_| Ok(Vec::new()))?;
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.proof_leaks", Safe, proof_leaks);

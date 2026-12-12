//! Wave 46 (GD), in the kernel and on the host: the RX 9070 XT's backend and node on the fake card after RT's start
//! ran the whole chain (`ktests_rdna4join::booted`), with the runtime made by `cardrt::make` and the backend over
//! the model as the card's mappings (`jobfake::FakeBars`: VRAM by offset, BAR5 by byte), so the table stores, the clears of
//! new objects and the HDP flushes all reach the one model, as on the card they reach the one card. This file: the
//! rig, INFO against Linux's answers of 5.11. (`9070xt-info.txt`), GEM objects with radeonsi's flags.
//! `ktests_rdna4gdvm` has the VMs, `ktests_rdna4gdnode` the jobs' seam, the node, the dma-bufs and the proof,
//! `ktests_rdna4gdneg` FW_VERSION's whole table and the refusals.

use crate::hw::heap::CarveIo;
use crate::ktests_hw::{BASE, KERNEL, KMem, gem};
use crate::ktests_rdna4join::{booted, regs};
use crate::rdna4::cardbootfake::FakeChip;
use crate::rdna4::cardcarve::HdpFlush;
use crate::rdna4::cardgpu::{CardGpu, CardPm, Inputs};
use crate::rdna4::jobfake::{BarsOf, FakeBars};
use crate::rdna4::cardinfo;
use crate::rdna4::cardrt::{self, RtInputs};
use crate::rdna4::ownerio::{OwnerIo, RegHdp};
use crate::rdna4::gfxoff::GfxOff;
use crate::rdna4::regs14::Regs14;
use crate::rdna4::thermal::Thermal;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use drm::device::{self, Driver, Place};
use drm::file::MinorKind;
use drm::gem::AMDGPU_GEM_CREATE_GFX12_DCC;
use drm::gpu::{BoPlace, GpuDevice};
use drm::node::{OpenDrm, open_device};
use drm::uapi::*;
use drm::wire::Wire;
use ksync::Mutex;
use ktest::kassert;
use rdna4_core::metrics14::Metrics;

pub(crate) const P: u64 = 4096;
pub(crate) const M: u64 = 1 << 20;
/// What the INFO answers are written to in `KMem`.
const OUT: u64 = 1024;
/// Linux's GTT on the Gaming-PC of 5.11. (the capture's MEMORY answer): the rig's GTT is as large. Linux pinned
/// 0xbdc000 bytes of it (`gart_pin_size`), BitsOS nothing yet (spec section 7, `info-pinned`).
pub(crate) const GTT_TOTAL: u64 = 0x5_d7ed_0000;
const LINUX_GTT_PINNED: u64 = 0xbd_c000;

/// The metrics table through the session's thermal taker, over the model (`liveih::metrics` on the card).
pub(crate) struct FakePm {
    pub(crate) bars: &'static FakeBars,
    pub(crate) thermal: Mutex<Thermal>,
    pub(crate) reads: core::sync::atomic::AtomicU32,
    /// The session's GFXOFF and the model's registers: `awake` holds it as `livepm::hold_in` does on the card.
    pub(crate) gfx: Option<(Arc<GfxOff>, Regs14)>,
}

impl CardPm for FakePm {
    fn metrics(&self) -> Result<Metrics, String> {
        self.reads.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        let mut t = self.thermal.lock();
        self.bars.lend(|m| t.read_metrics(m, 0))?
    }
    /// `livepm::hold_in` over the model: DisallowGfxOff first when the Allow went out, `f` only when the block is
    /// awake, the hold given back after it (the model refuses a GC access while GFXOFF is allowed, `fakelate`).
    fn awake(&self, f: &mut dyn FnMut()) -> Result<(), String> {
        let Some((g, regs)) = &self.gfx else {
            f();
            return Ok(());
        };
        let awake = self.bars.lend(|m| g.hold_locked(m, regs))?;
        if awake {
            f();
        }
        self.bars.lend(|m| g.release(crate::gpucore::psp::Hw::now_us(m)))?;
        if awake { Ok(()) } else { Err(String::from("GFXOFF could not be taken back")) }
    }
}

/// The fake card with its backend.
pub(crate) struct Rig {
    pub(crate) c: FakeChip,
    pub(crate) bars: &'static FakeBars,
    pub(crate) gpu: Arc<CardGpu>,
}

impl Drop for Rig {
    /// The model's memory goes with the rig; only its empty holder stays (the heap's windows are slices of it).
    fn drop(&mut self) {
        drop(self.bars.take());
    }
}

/// The heap's windows over the model. The fake BAR0 is no device memory the kernel's mapper knows (the card's is
/// the owner's write-combined BAR0), so no program maps a VRAM object here.
pub(crate) struct NoProgramMaps(pub(crate) OwnerIo);

impl CarveIo for NoProgramMaps {
    fn map(&self, range: core::ops::Range<u64>, kind: crate::hw::heap::MemKind) -> Option<Arc<dyn crate::hw::heap::Window>> {
        self.0.map(range, kind)
    }
    fn barrier(&self) {
        self.0.barrier()
    }
    fn mappable(&self) -> bool {
        false
    }
}

/// The heap's raw windows over the model for a rig.
pub(crate) type RawIo = fn(OwnerIo, &'static FakeBars) -> Arc<dyn CarveIo>;

/// The booted fake card under `key`, its runtime and its backend.
pub(crate) fn rig(key: u8) -> Result<Rig, String> {
    rig_over(key, |io, _| Arc::new(NoProgramMaps(io)))
}

/// `rig` with the heap's raw windows from `raw` (`ktests_rdna4ms`: VRAM objects programs map).
#[inline(never)]
pub(crate) fn rig_over(key: u8, raw: RawIo) -> Result<Rig, String> {
    let mut c = booted(key)?;
    let (n, _) = regs(&c.fake.att)?;
    let f = c.fake.s.flush_regs(&n).ok_or("no flush registers")?;
    let l = c.fake.s.layout.clone().ok_or("no layout")?;
    let model = c.fake.m.take().ok_or("no model")?;
    let bars: &'static FakeBars = Box::leak(Box::new(FakeBars::new(model, l.vram_bytes)));
    let raw = raw(OwnerIo { vram: bars }, bars);
    let hdp: Arc<dyn HdpFlush> = Arc::new(RegHdp { regs: bars, hdp: f.hdp, memsize: f.memsize, hang: &bars.hang });
    let bar0 = c.fake.facts.bar0.ok_or("no BAR0")?;
    let rt = Arc::new(cardrt::make(&mut c.fake.s, &n, RtInputs { bar0, raw, hdp, tcc: 32, gtt_total: GTT_TOTAL })?);
    let facts = cardinfo::facts(&c.fake.s, &c.fake.att, &c.fake.facts)?;
    let thermal = core::mem::take(&mut c.fake.s.nb.ih.as_mut().ok_or("no IH")?.reader.thermal);
    let gfx = match c.fake.s.late.gfxoff_if_made().cloned() {
        Some(g) => Some((g, bars.lend(|m| m.regs.clone())?)),
        None => None,
    };
    let pm = Arc::new(FakePm { bars, thermal: Mutex::named("amdgpu.rdna4.gd.thermal", thermal), reads: Default::default(), gfx });
    let pci = identity(&c.fake.facts);
    let (disc, vram_bytes) = (c.fake.att.discovery.clone(), c.fake.att.vram_bytes);
    let gpu = CardGpu::new(Inputs { rt, bars: Arc::new(BarsOf(bars)), pm, facts, mc_base: l.mc_base, flush: f, pci, disc, vram_bytes, gop: None });
    Ok(Rig { c, bars, gpu })
}

/// The fake card's identity as `hw::live::pci_identity_of` builds a real one, from the attach's facts (the fake card
/// is in no PCI view: `Place::Own`).
pub(crate) fn identity(f: &crate::rdna4::attach::PciFacts) -> drm::device::PciIdentity {
    drm::device::PciIdentity {
        domain: f.key.segment,
        bus: f.key.bus,
        slot: f.key.dev,
        func: f.key.func,
        vendor: f.vendor,
        device: f.device,
        subsystem_vendor: f.subsystem.0,
        subsystem_device: f.subsystem.1,
        revision: f.revision,
        class: f.class,
        driver: "amdgpu",
        place: Place::Own,
    }
}

/// The backend on a node of its own and one file on it.
pub(crate) fn file(r: &Rig) -> Result<(Arc<device::Device>, Arc<OpenDrm>), String> {
    let dev = device::register(r.gpu.clone() as Arc<dyn Driver>).map_err(|e| format!("register: errno {e}"))?;
    let f = open_device(dev.clone(), MinorKind::Render, false).map_err(|e| format!("open: errno {e}"))?;
    Ok((dev, f))
}

/// One INFO query: the bytes Linux would copy out (`size` of them).
pub(crate) fn info(f: &OpenDrm, m: &KMem, q: u32, a: [u32; 4], size: u32) -> Result<Vec<u8>, i64> {
    let mut req = drm_amdgpu_info::ZERO;
    (req.return_pointer, req.return_size, req.query) = (BASE + OUT, size, q);
    let _ = a.encode(&mut req.anon0.bytes);
    let mut b = [0u8; 32];
    let _ = req.encode(&mut b);
    {
        let mut g = m.0.lock();
        g[..32].copy_from_slice(&b);
        g[OUT as usize..].fill(0xa5);
    }
    f.ioctl_as(DRM_IOCTL_AMDGPU_INFO, BASE, m, KERNEL)?;
    Ok(m.0.lock()[OUT as usize..OUT as usize + size as usize].to_vec())
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    crate::gpucore::ucode::le32(b, at).unwrap_or(0)
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from(u32_at(b, at)) | u64::from(u32_at(b, at + 4)) << 32
}

/// Linux 7.3.1's answers on this card (host/tests/dr/fixtures/9070xt-info.txt): (query, request, size, bytes).
fn captured() -> Vec<(u32, [u32; 4], u32, Vec<u8>)> {
    const CARD: &str = include_str!("../../../../host/tests/dr/fixtures/9070xt-info.txt");
    let hex = |s: &str| (0..s.len() / 2).filter_map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()).collect::<Vec<u8>>();
    CARD.lines()
        .filter(|l| l.starts_with("Q "))
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let a: Vec<u32> = w.get(2)?.trim_start_matches("a=").split(',').filter_map(|x| x.parse().ok()).collect();
            let (sz, data) = w.get(3)?.trim_start_matches("sz=").split_once(':')?;
            Some((u32::from_str_radix(w.get(1)?.trim_start_matches("0x"), 16).ok()?, [*a.first()?, *a.get(1)?, *a.get(2)?, *a.get(3)?], sz.parse().ok()?, hex(data)))
        })
        .collect()
}

/// `drm_amdgpu_info_hw_ip.available_rings` (offset 24) of VCN_ENC and JPEG: Linux has one each, the chain starts
/// neither (spec section 7, `info-vcn`).
const AVAILABLE_RINGS: usize = 24;

/// INFO equals Linux's answers of this card where the card's facts decide them; the declared differences only.
#[inline(never)]
pub(crate) fn info_as_linux() -> ktest::TestResult {
    let r = rig(0x60)?;
    let (dev, f) = file(&r)?;
    let res = info_checks(&r, &f);
    drop(f);
    device::unregister(&dev);
    res
}

fn info_checks(r: &Rig, f: &OpenDrm) -> ktest::TestResult {
    let m = KMem::new();
    let all = captured();
    kassert!(all.len() == 20, "{} captured queries", all.len());
    let mut equal = 0;
    for (q, a, sz, want) in all {
        let got = info(f, &m, q, a, sz).map_err(|e| format!("query {q:#x} {a:?}: errno {e}"))?;
        match q {
            // Linux 7.3.1's struct is 440 bytes (the capture's last 8 are the tool's fill); the uAPI's has the pad.
            AMDGPU_INFO_DEV_INFO => kassert!(got[..440] == want[..440], "DEV_INFO differs at byte {:?}", got.iter().zip(&want).position(|(x, y)| x != y)),
            // No copy ring for programs until Georg answered `job-sdma-priv-hang` (`cardinfo::PROGRAM_COPY_JOBS`;
            // then one where Linux answers both, spec section 7 `job-sdma-one`), the rest Linux's.
            AMDGPU_INFO_HW_IP_INFO if a[0] == AMDGPU_HW_IP_DMA => {
                let rest = AVAILABLE_RINGS + 4;
                let ours = if crate::rdna4::cardinfo::PROGRAM_COPY_JOBS { 1 } else { 0 };
                kassert!(got[..AVAILABLE_RINGS] == want[..AVAILABLE_RINGS] && got[rest..] == want[rest..] && u32_at(&got, AVAILABLE_RINGS) == ours && u32_at(&want, AVAILABLE_RINGS) == 3, "HW_IP DMA: {got:x?}");
            }
            AMDGPU_INFO_HW_IP_INFO if a[0] == AMDGPU_HW_IP_VCN_ENC || a[0] == AMDGPU_HW_IP_VCN_JPEG => {
                kassert!(got[..AVAILABLE_RINGS] == want[..AVAILABLE_RINGS] && u32_at(&got, AVAILABLE_RINGS) == 0 && u32_at(&want, AVAILABLE_RINGS) == 1, "HW_IP {}: {got:x?}", a[0]);
            }
            // The sizes: VRAM's, the CPU's part of it, GTT's; what is usable differs by the pins (declared).
            AMDGPU_INFO_MEMORY => {
                for at in [0, 32, 64] {
                    kassert!(got[at..at + 8] == want[at..at + 8], "MEMORY at byte {at}: {:#x}, Linux {:#x}", u64_at(&got, at), u64_at(&want, at));
                }
                kassert!(u64_at(&got, 72) == GTT_TOTAL && u64_at(&want, 72) == GTT_TOTAL - LINUX_GTT_PINNED, "GTT usable {:#x}", u64_at(&got, 72));
            }
            AMDGPU_INFO_VRAM_GTT => kassert!(u64_at(&got, 16) == GTT_TOTAL && u64_at(&want, 16) == GTT_TOTAL - LINUX_GTT_PINNED, "VRAM_GTT's GTT {:#x}", u64_at(&got, 16)),
            _ => {
                kassert!(got == want, "query {q:#x} {a:?}: {got:x?}, Linux {want:x?}");
                equal += 1;
            }
        }
    }
    // HW_IP_INFO x7 (VCN_ENC, JPEG and DMA apart), FW_VERSION x4 (ME, PFP, MEC, VCN), VIDEO_CAPS x2, MAX_IBS.
    kassert!(equal == 14, "{equal} answers byte for byte");
    registers(f, &m)?;
    sensors(r, f, &m)
}

fn registers(f: &OpenDrm, m: &KMem) -> ktest::TestResult {
    let rd = |dw: u32| info(f, m, AMDGPU_INFO_READ_MMR_REG, [dw, 1, 0xffff_ffff, 0], 4);
    kassert!(rd(drm::profile_9070xt::GB_ADDR_CONFIG).map(|b| u32_at(&b, 0)) == Ok(drm::profile_9070xt::GB_ADDR_CONFIG_VALUE), "GB_ADDR_CONFIG");
    for reg in drm::profile_9070xt::RADEON_9070XT.registers {
        kassert!(rd(reg.offset).is_ok(), "the allowed register {:#x} does not read", reg.offset);
    }
    kassert!(rd(0x1260) == Err(linux::errno::EFAULT), "a register outside soc24's list");
    let t = |m: &KMem| info(f, m, AMDGPU_INFO_TIMESTAMP, [0; 4], 8).map(|b| u64_at(&b, 0));
    let (a, b) = (t(m).map_err(|e| format!("TIMESTAMP: errno {e}"))?, t(m).map_err(|e| format!("TIMESTAMP: errno {e}"))?);
    kassert!(b >= a, "TIMESTAMP went back: {a} then {b}");
    Ok(())
}

/// SENSOR under Linux's formulae over the model's metrics table (`fakethermal::IDLE`, the card idle on 18.11.).
fn sensors(r: &Rig, f: &OpenDrm, m: &KMem) -> ktest::TestResult {
    let s = |ty: u32| info(f, m, AMDGPU_INFO_SENSOR, [ty, 0, 0, 0], 4).map(|b| u32_at(&b, 0));
    let edge = r.bars.lend(|m| m.pmfw.thm.temps.edge)?;
    let want = [
        (AMDGPU_INFO_SENSOR_GFX_SCLK, Ok(69)),
        (AMDGPU_INFO_SENSOR_GFX_MCLK, Ok(456)),
        (AMDGPU_INFO_SENSOR_GPU_TEMP, Ok(u32::from(edge) * 1000)),
        (AMDGPU_INFO_SENSOR_GPU_LOAD, Ok(5)),
        (AMDGPU_INFO_SENSOR_GPU_AVG_POWER, Ok(26)),
        (AMDGPU_INFO_SENSOR_VDDGFX, Ok(497)),
        (AMDGPU_INFO_SENSOR_VDDNB, Err(linux::errno::EINVAL)),
        (AMDGPU_INFO_SENSOR_GPU_INPUT_POWER, Err(linux::errno::EINVAL)),
        (AMDGPU_INFO_SENSOR_STABLE_PSTATE_GFX_SCLK, Ok(1660)),
        (AMDGPU_INFO_SENSOR_STABLE_PSTATE_GFX_MCLK, Ok(1258)),
        (AMDGPU_INFO_SENSOR_PEAK_PSTATE_GFX_SCLK, Ok(2400)),
        (AMDGPU_INFO_SENSOR_PEAK_PSTATE_GFX_MCLK, Ok(1258)),
    ];
    for (ty, w) in want {
        kassert!(s(ty) == w, "sensor {ty}: {:?}, Linux {w:?}", s(ty));
    }
    // The table's sensors read it through the transfer (Linux's 1 ms cache decides how often: `metrics_cache`).
    let transfers = r.bars.lend(|m| m.pmfw.thm.transfers)?;
    kassert!(transfers >= 1, "no metrics transfer went out");
    let p = r.gpu.pm_sample().ok_or("no sample")?;
    kassert!(p.gfx_mhz == Some(69) && p.busy_pct == Some(5) && p.avg_mw == Some(26_000) && p.cur_mw.is_none() && p.vddnb_mv.is_none(), "{p:?}");
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.info", Safe, info_as_linux);

/// A GEM object as the uAPI made it: its place, its first page's VRAM offset (None in GTT) and its size.
fn placed(r: &Rig, f: &OpenDrm, h: u32) -> Result<(Option<BoPlace>, Option<u64>, u64), String> {
    let bo = f.drm_file().bo(h).ok_or("no object")?;
    let base = r.gpu.io().rt.mem.heaps.carve.phys_base();
    let off = bo.memory().page_phys(0).and_then(|p| p.checked_sub(base)).filter(|o| *o < r.gpu.io().rt.mem.visible);
    Ok((bo.place(), off, bo.size()))
}

/// GEM objects in VRAM and GTT with radeonsi's flags through GEM_CREATE: where each lands, its alignment, its CPU
/// view, INFO's usage moving and coming back, the fall-back to GTT with VRAM full.
#[inline(never)]
pub(crate) fn gem_flags() -> ktest::TestResult {
    let r = rig(0x61)?;
    let (dev, f) = file(&r)?;
    let res = gem_checks(&r, &f);
    drop(f);
    device::unregister(&dev);
    res?;
    let h = r.gpu.io().rt.mem.heaps.bytes();
    kassert!(h.user_used == 0 && r.gpu.memory().gtt_usage == 0, "left: {h:?}, GTT {}", r.gpu.memory().gtt_usage);
    Ok(())
}

fn gem_checks(r: &Rig, f: &OpenDrm) -> ktest::TestResult {
    let m = KMem::new();
    let before = r.gpu.memory();
    let (vram, gtt) = (AMDGPU_GEM_DOMAIN_VRAM, AMDGPU_GEM_DOMAIN_GTT);
    let (cpu, nocpu, uswc, cleared) = (AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED, AMDGPU_GEM_CREATE_NO_CPU_ACCESS, AMDGPU_GEM_CREATE_CPU_GTT_USWC, AMDGPU_GEM_CREATE_VRAM_CLEARED);
    let dcc = AMDGPU_GEM_CREATE_GFX12_DCC as u32;
    // (domains, flags, size, alignment the VRAM offset must have)
    let cases = [
        (vram, cpu | cleared, M, P),
        (vram, nocpu | cleared, 2 * M, 2 * M),
        (vram, dcc | nocpu, 4 * M, r.gpu.io().rt.mem.dcc_align),
        (vram | gtt, uswc | cpu, 64 * P, P),
        (gtt, uswc | cpu, 16 * P, 0),
        (gtt, cpu, 8 * P, 0),
    ];
    let mut handles = Vec::new();
    let mut vram_bytes = 0;
    for (domains, flags, size, align) in cases {
        let mut c = drm_amdgpu_gem_create::ZERO;
        c.set_in(&drm_amdgpu_gem_create_in { bo_size: size, alignment: if align == 2 * M { align } else { 0 }, domains: u64::from(domains), domain_flags: u64::from(flags) });
        m.put(&c);
        f.ioctl_as(DRM_IOCTL_AMDGPU_GEM_CREATE, BASE, &m, KERNEL).map_err(|e| format!("GEM_CREATE {domains:#x} {flags:#x}: errno {e}"))?;
        let h = m.take::<drm_amdgpu_gem_create>().ok_or("decode")?.out().handle;
        let (place, off, got) = placed(r, f, h)?;
        if domains & vram != 0 {
            let o = off.ok_or("a VRAM object outside BAR0")?;
            kassert!(place == Some(BoPlace::Vram) && o.is_multiple_of(align) && got == size, "{flags:#x}: {place:?} at {o:#x}, {got} bytes");
            vram_bytes += size;
        } else {
            kassert!(place == Some(BoPlace::Gtt) && off.is_none(), "{flags:#x}: {place:?}");
        }
        handles.push(h);
    }
    // The CPU's view of a VRAM object (BAR0, the heap's window): cleared, written, read back at both ends.
    let bo = f.drm_file().bo(handles[0]).ok_or("no object")?;
    for at in [0, M - 8] {
        let mut b = [0xffu8; 8];
        kassert!(bo.read(at, &mut b) && b == [0; 8], "not cleared at {at:#x}: {b:x?}");
        kassert!(bo.write(at, b"radeonsi") && bo.read(at, &mut b) && &b == b"radeonsi", "written and read back at {at:#x}");
    }
    drop(bo);
    let now = r.gpu.memory();
    kassert!(now.vram_usage == before.vram_usage + vram_bytes && now.gtt_usage == before.gtt_usage + 24 * P, "usage {:#x} -> {:#x}, GTT {:#x} -> {:#x}", before.vram_usage, now.vram_usage, before.gtt_usage, now.gtt_usage);
    for h in handles {
        m.put(&drm_gem_close { handle: h, pad: 0 });
        f.ioctl_as(DRM_IOCTL_GEM_CLOSE, BASE, &m, KERNEL).map_err(|e| format!("GEM_CLOSE: errno {e}"))?;
    }
    let after = r.gpu.memory();
    kassert!(after.vram_usage == before.vram_usage && after.gtt_usage == before.gtt_usage, "usage after the closes: {:#x} GTT {:#x}", after.vram_usage, after.gtt_usage);
    // VRAM full (the heap's kernel objects over every free range): a VRAM object comes from GTT, Linux's fall-back.
    crate::ktests_rdna4heap::fill(&mut r.gpu.io().rt.mem.heap.lock(), crate::rdna4::vramheap::Use::Kernel);
    let h = gem(f, &m, 2 * M, vram, cpu)?;
    kassert!(placed(r, f, h)?.0 == Some(BoPlace::Gtt), "the fall-back to GTT");
    m.put(&drm_gem_close { handle: h, pad: 0 });
    f.ioctl_as(DRM_IOCTL_GEM_CLOSE, BASE, &m, KERNEL).map_err(|e| format!("GEM_CLOSE: errno {e}"))?;
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.gem", Safe, gem_flags);

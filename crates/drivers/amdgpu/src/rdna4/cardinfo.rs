//! Wave 46 (GD): what INFO answers for the RX 9070 XT from the card itself, as Linux 7.3.1's `amdgpu_info_ioctl`
//! builds it (amdgpu_kms.c:654-1290) from what its init learned: DEV_INFO with the chain's CUs, render backends,
//! TA_CNTL2 and DPM clocks, FW_VERSION from the files the chain had the secure processor load and the versions MES
//! and the PMFW answered, the rings that came up, the allowed registers, the clock counter and the sensors of the
//! PMFW's metrics table. Everything else of DEV_INFO is the chip's and stays as Linux answered it on this card
//! (`drm::profile_9070xt`): the VA layout, the caches, the memory type and width (Linux reads those from the VBIOS,
//! which BitsOS does not read), the PCIe generation and width (spec section 7, `info-pcie`).

use super::attach::{Attached, PciFacts};
use super::fwlist::{Id, Role};
use super::session::Session;
use crate::hw::TscRegs;
use crate::hw::chip::{self, ChipFacts};
use crate::hw::RegIo as InfoRegs;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use drm::gpu::{Firmware, HW_IP_NUM, Sensor};
use drm::profile_9070xt::{GB_ADDR_CONFIG, RADEON_9070XT};
use drm::uapi::*;
use rdna4_core::metrics14::{MILLI, Metrics};
use rdna4_core::smu14::{CLOCKS, DpmTable, GFXCLK};

/// `AMDGPU_IDS_FLAGS_GANG_SUBMIT` (Linux 7.3.1's amdgpu_drm.h; newer than the generated 6.6 header): every device
/// that is not an SR-IOV function (kms.c:979-980).
pub const IDS_FLAGS_GANG_SUBMIT: u64 = 0x10;
/// `UCLK`'s place in `smu14::CLOCKS`.
const UCLK: usize = 2;

/// Linux's `smu->pstate_table` for GFXCLK and UCLK (`smu_v14_0_2_populate_umd_state_clk`, smu_v14_0_2_ppt.c:1532-1580),
/// MHz: what SENSOR's STABLE and PEAK queries answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pstates {
    pub gfx_standard: u32,
    pub gfx_peak: u32,
    pub mem_standard: u32,
    pub mem_peak: u32,
}

/// What the backend answers from the chain of this boot.
#[derive(Clone, Debug)]
pub struct CardFacts {
    pub chip: ChipFacts,
    pub pstates: Pstates,
    /// SMUIO's GOLDEN_TSC pair by byte.
    pub tsc: Option<TscRegs>,
}

/// The first and last level of a clock's DPM table, MHz.
fn ends(s: &Session, at: usize) -> Result<(u32, u32), String> {
    let ppclk = CLOCKS[at].ppclk;
    let t: Option<&DpmTable> = s.pmfw.facts.dpm.iter().find(|t| t.ppclk == ppclk);
    t.and_then(|t| Some((*t.mhz.first()?, *t.mhz.last()?))).ok_or_else(|| format!("the PMFW gave no {} levels in this boot", CLOCKS[at].name))
}

/// The facts of a chain that came through to its last stage. `Err` in plain words when a stage the answer needs did
/// not pass, or the card is not the profile's.
pub fn facts(s: &Session, att: &Attached, pci: &PciFacts) -> Result<CardFacts, String> {
    let mut d = RADEON_9070XT.dev_info;
    if u32::from(pci.device) != d.device_id {
        return Err(format!("PCI device {:#x} is not the profile's {:#x}", pci.device, d.device_id));
    }
    let learned = s.cp.learned.as_ref().ok_or("gccp did not learn the shader arrays in this boot")?;
    let rev = att.rev_id.ok_or("the card's revision (STRAP0) was not read at the attach")?;
    let boot = s.gc.boot.as_ref().ok_or("gcboot did not read GB_ADDR_CONFIG in this boot")?;
    if !s.pmfw.passed {
        return Err(String::from("the power controller's start did not pass in this boot: no clocks to report"));
    }
    // kms.c:942-946 and soc24.c:387.
    d.pci_rev = u32::from(pci.revision);
    d.chip_rev = rev;
    d.external_rev = rdna4_core::devinfo::external_rev(rev);
    // gfx_v12_0_get_cu_info and setup_rb (kms.c:964, :1005-1008); num_rb_pipes is the configuration's, not the count.
    d.cu_bitmap = learned.bitmap;
    d.cu_active_number = learned.cus;
    d.enabled_rb_pipes_mask = learned.active_rb;
    let trunc = if learned.trunc_coord { u64::from(AMDGPU_IDS_FLAGS_CONFORMANT_TRUNC_COORD) } else { 0 };
    // No FUSION (a card), no PREEMPTION (no mcbp), no TMZ (V2 sets up no trusted memory), not a VF.
    d.ids_flags = IDS_FLAGS_GANG_SUBMIT | trunc;
    // amdgpu_dpm_get_sclk/mclk(adev, low) * 10: the ends of the DPM tables, MHz * 100 * 10 = kHz.
    let ((gmin, gmax), (mmin, mmax)) = (ends(s, GFXCLK)?, ends(s, UCLK)?);
    (d.min_engine_clock, d.max_engine_clock) = (u64::from(gmin) * 1000, u64::from(gmax) * 1000);
    (d.min_memory_clock, d.max_memory_clock) = (u64::from(mmin) * 1000, u64::from(mmax) * 1000);
    let sku = s.pmfw.facts.table.as_ref().ok_or("the PMFW's table was not read in this boot")?;
    let below = |c: u16, max: u32| if c != 0 && u32::from(c) < max { u32::from(c) } else { max };
    let pstates = Pstates { gfx_standard: below(sku.base_clock_ac, gmax), gfx_peak: below(sku.game_clock_ac, gmax), mem_standard: mmax, mem_peak: mmax };
    let chip = ChipFacts { dev_info: d, firmware: firmware(s), rings: rings(s), gb_addr_config: boot.gb_addr_config };
    Ok(CardFacts { chip, pstates, tsc: chip::tsc_regs(&att.discovery) })
}

/// Whether programs' copy jobs reach the card (spec section 7, row `job-sdma-priv-hang`). The copy engine's own
/// refusal is the only barrier between a program's SDMA IB and the card's SMU, PSP, flash and bridge registers, and
/// it is not measured on this card: Georg decides. Until he answered, the card reports no DMA ring (`rings`, so the
/// uAPI makes no DMA entity) and `CardGpu::submit` refuses a program's DMA job; the kernel's own SDMA frames
/// (`sdmastage`, `sdmarungs`) are not programs' and stay.
pub const PROGRAM_COPY_JOBS: bool = false;

/// The rings Linux's ring tests made ready (`sched.ready`): GFX and the four compute queues once `gcring` tested
/// them on the queues MES mapped. DMA: none while `PROGRAM_COPY_JOBS` is off; then one, the one ring the job half
/// takes programs' copy jobs on (SDMA0; Linux answers both engines, spec section 7 `job-sdma-one`), once `sdma`
/// started it. VCN and JPEG are not started by the chain: none (Linux has one each, spec section 7 `info-vcn`).
fn rings(s: &Session) -> [u32; HW_IP_NUM] {
    let mut r = [0; HW_IP_NUM];
    let profile = |ty: u32| RADEON_9070XT.hw_ip(ty).map_or(0, |h| h.rings);
    if s.mes.kq && s.rings.passed {
        r[AMDGPU_HW_IP_GFX as usize] = profile(AMDGPU_HW_IP_GFX);
        r[AMDGPU_HW_IP_COMPUTE as usize] = profile(AMDGPU_HW_IP_COMPUTE);
    }
    if PROGRAM_COPY_JOBS && s.sdma.up.is_some() {
        r[AMDGPU_HW_IP_DMA as usize] = profile(AMDGPU_HW_IP_DMA).min(1);
    }
    r
}

/// The image of a file the secure processor took in this boot (`Session::loaded`).
const fn image_of(role: Role) -> Option<Id> {
    Some(match role {
        Role::Sdma => Id::SdmaRs64,
        Role::Pfp => Id::Rs64Pfp,
        Role::Me => Id::Rs64Me,
        Role::Mec => Id::Rs64Mec,
        Role::Imu => Id::ImuI,
        Role::Rlc => Id::RlcG,
        Role::Vcn => Id::Vcn,
        Role::Dmcub => Id::Dmcub,
        Role::Smc | Role::Mes => return None,
    })
}

/// FW_VERSION's whole table as `amdgpu_firmware_info` answers on this card (kms.c:222-370): each loaded file's
/// version (`fwlist::versions`), MES's and the KIQ's from their engines (`hw::chip::with_mes`), the PMFW's own
/// answer for SMC (`with_smc`), and 0/0 for what Linux keeps but the card has or BitsOS never loads: VCE, UVD, GMC,
/// CE, the RLC's restore lists, RLCP, RLCV, MEC2, DMCU, TOC, CAP, VPE (all 0 in Linux's answer of 18.11.), and the
/// secure processor's own SOS, ASD and applications (Linux answers their file versions; spec section 7 `info-fw-psp`).
pub fn firmware(s: &Session) -> Vec<Firmware> {
    let loaded = |role: Role| -> (u32, u32) {
        let v = s.versions.iter().find(|v| v.role == role);
        match (v, image_of(role)) {
            (Some(v), Some(id)) if s.loaded.iter().any(|l| l.0 == id) => (v.ucode, v.feature),
            _ => (0, 0),
        }
    };
    let fw = |fw_type, index, (ver, feature): (u32, u32)| Firmware { fw_type, index, ver, feature };
    let mut t = alloc::vec![
        fw(AMDGPU_INFO_FW_VCE, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_UVD, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_GMC, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_GFX_ME, 0, loaded(Role::Me)),
        fw(AMDGPU_INFO_FW_GFX_PFP, 0, loaded(Role::Pfp)),
        fw(AMDGPU_INFO_FW_GFX_CE, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_GFX_RLC, 0, loaded(Role::Rlc)),
        fw(AMDGPU_INFO_FW_GFX_RLC_RESTORE_LIST_CNTL, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_GFX_RLC_RESTORE_LIST_GPM_MEM, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_GFX_RLC_RESTORE_LIST_SRM_MEM, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_GFX_RLCP, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_GFX_RLCV, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_GFX_MEC, 0, loaded(Role::Mec)),
        fw(AMDGPU_INFO_FW_GFX_MEC, 1, (0, 0)),
        fw(AMDGPU_INFO_FW_SMC, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_SDMA, 0, loaded(Role::Sdma)),
        fw(AMDGPU_INFO_FW_SDMA, 1, loaded(Role::Sdma)),
        fw(AMDGPU_INFO_FW_SOS, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_ASD, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_VCN, 0, (loaded(Role::Vcn).0, 0)),
        fw(AMDGPU_INFO_FW_DMCU, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_DMCUB, 0, (loaded(Role::Dmcub).0, 0)),
        fw(AMDGPU_INFO_FW_TOC, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_CAP, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_MES_KIQ, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_MES, 0, (0, 0)),
        fw(AMDGPU_INFO_FW_IMU, 0, (loaded(Role::Imu).0, 0)),
        fw(AMDGPU_INFO_FW_VPE, 0, (0, 0)),
    ];
    // TA_FW_TYPE_PSP_XGMI .. TA_FW_TYPE_PSP_SECUREDISPLAY (kms.c:288-322; any other index is EINVAL).
    t.extend((2..=7).map(|i| fw(AMDGPU_INFO_FW_TA, i, (0, 0))));
    let mes = s.mes.up.as_ref().map(|u| (u.sched_version, u.kiq_version));
    chip::with_smc(chip::with_mes(t, (mes.map(|m| m.0), mes.map(|m| m.1))), s.pmfw.facts.version)
}

/// `soc24_read_register` (soc24.c:152-170) over BAR5: GB_ADDR_CONFIG is the value `gcboot` read (Linux's cached
/// `gfx.config.gb_addr_config`, :141-145), any other register of the allowed list is read live, unless the card is
/// `lost`. No entry of the list is GRBM-indexed on SOC24, so a SE/SH is never selected. Nothing outside the list
/// and the TSC pair (`hw::clock_counter`) is ever read here, and nothing is written.
pub fn read_register(regs: &dyn InfoRegs, facts: &CardFacts, dword: u32, lost: bool) -> Option<u32> {
    if dword == GB_ADDR_CONFIG {
        return Some(facts.chip.gb_addr_config);
    }
    let listed = RADEON_9070XT.registers.iter().any(|r| r.offset == dword && !r.indexed);
    if listed && !lost { regs.read(dword.checked_mul(4)?) } else { None }
}

/// Whether a sensor reads the metrics table.
pub fn needs_table(s: Sensor) -> bool {
    without_table(s, &Pstates::default()).is_none()
}

/// A sensor's answer that needs no metrics table; `None` for one that does.
fn without_table(s: Sensor, p: &Pstates) -> Option<Option<u32>> {
    Some(match s {
        Sensor::StablePstateSclk => Some(p.gfx_standard),
        Sensor::StablePstateMclk => Some(p.mem_standard),
        Sensor::PeakPstateSclk => Some(p.gfx_peak),
        Sensor::PeakPstateMclk => Some(p.mem_peak),
        Sensor::Vddnb | Sensor::GpuInputPower => None,
        _ => return None,
    })
}

/// A sensor in INFO's units (kms.c:1164-1284 over `smu_v14_0_2_read_sensor`, smu_v14_0_2_ppt.c:801-880, and
/// `smu_read_sensor`'s pstates, amdgpu_smu.c:3190-3205). `None` is Linux's EINVAL: VDDNB and GPU_INPUT_POWER are
/// not this SMU's (-EOPNOTSUPP), and AVG_POWER's fall-back to the input power fails with them. `m` is a metrics read
/// that came through; the pstates need none.
pub fn sensor(s: Sensor, m: Option<&Metrics>, p: &Pstates) -> Option<u32> {
    if let Some(a) = without_table(s, p) {
        return a;
    }
    let m = m?;
    Some(match s {
        // Both * 100 in read_sensor and / 100 in kms.c: MHz.
        Sensor::GfxSclk => u32::from(m.gfxclk()),
        Sensor::GfxMclk => m.uclk_now,
        // AMDGPU_PP_SENSOR_GPU_TEMP is the edge temperature (kgd_pp_interface.h:149-150).
        Sensor::GpuTemp => u32::from(m.temps.edge) * MILLI,
        Sensor::GpuLoad => u32::from(m.gfx_activity),
        // W * 1000 in read_sensor, / 1000 in kms.c.
        Sensor::GpuAvgPower => u32::from(m.socket_power),
        Sensor::Vddgfx => u32::from(m.vddgfx),
        _ => return None,
    })
}

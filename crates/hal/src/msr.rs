//! Model-specific registers (owner: CP). Reading an MSR the CPU does not implement raises #GP, and `read` has
//! no fault recovery, so the API is limited to named ones the kernel needs; MCP's `msr_read` goes through
//! `read_checked`, which allows only MSRs that CPUID (or a bank's STATUS) says exist.

use core::sync::atomic::{AtomicU64, Ordering};

pub const IA32_APIC_BASE: u32 = 0x1B;
/// TSC adjust (exists with CPUID 7.0 EBX bit 1, `tsc_adjust`); firmware may leave it non-zero per core.
pub const IA32_TSC_ADJUST: u32 = 0x3B;
pub const IA32_MTRRCAP: u32 = 0xFE;
pub const IA32_MCG_CAP: u32 = 0x179;
pub const IA32_MCG_STATUS: u32 = 0x17A;
pub const IA32_PAT: u32 = 0x277;
/// AMD RAPL energy unit and the core/package energy counters (CPUID `rapl`; CP-5's idle-power check reads them
/// through MCP `msr_read`).
pub const AMD_RAPL_POWER_UNIT: u32 = 0xC001_0299;
pub const AMD_CORE_ENERGY_STATUS: u32 = 0xC001_029A;
pub const AMD_PKG_ENERGY_STATUS: u32 = 0xC001_029B;
/// Intel RAPL energy unit, package and core (PP0) energy counters (linux-7.3.1/arch/x86/include/asm/msr-index.h:490,
/// 493, 503). Intel has no CPUID bit for them; `intel_rapl_model` decides (CP-6). PSys (0x64D) is left out: it
/// is missing on some desktop parts and `read` cannot recover from the #GP.
pub const INTEL_RAPL_POWER_UNIT: u32 = 0x606;
pub const INTEL_PKG_ENERGY_STATUS: u32 = 0x611;
pub const INTEL_PP0_ENERGY_STATUS: u32 = 0x639;
/// HWP enable (bit 0; exists with CPUID 6 EAX bit 7, `hwp`). SDM Vol. 3B 15.4.2: the other HWP MSRs may only be
/// accessed once this bit is set, else #GP; firmware may leave it clear and `cpu::hwp` sets it like Linux's
/// intel_pstate (linux-7.3.1/drivers/cpufreq/intel_pstate.c:2007, before it reads the capabilities at :1166).
pub const IA32_PM_ENABLE: u32 = 0x770;
/// Highest/guaranteed/efficient/lowest performance in HWP units (CPUID `hwp` and IA32_PM_ENABLE bit 0; SDM Vol.
/// 3B 15.4.3). `smp` reads byte 0 (highest) on hybrid Intel CPUs for the capacity hint (CP-6).
pub const IA32_HWP_CAPABILITIES: u32 = 0x771;
/// HWP notification enables (CPUID `hwp_notify`); the one HWP MSR that may be written with HWP off.
pub const IA32_HWP_INTERRUPT: u32 = 0x773;
/// This CPU's HWP request: minimum, maximum, desired, EPP, activity window (`cpu::hwp::request_value`).
pub const IA32_HWP_REQUEST: u32 = 0x774;
/// Speculation control (CPUID 7.0 EDX bit 26) and what the CPU says about itself (bit 29), `cpu::spec_ctrl_wanted`.
pub const IA32_SPEC_CTRL: u32 = 0x48;
pub const IA32_ARCH_CAPABILITIES: u32 = 0x10A;
/// TSC-deadline timer target (exists with CPUID 1 ECX bit 24, `tsc_deadline_timer`; CP-5's `apic::timer`).
pub const IA32_TSC_DEADLINE: u32 = 0x6E0;
/// CET enables for user and supervisor mode (exist with CPUID SHSTK or IBT).
pub const IA32_U_CET: u32 = 0x6A0;
pub const IA32_S_CET: u32 = 0x6A2;
pub const IA32_MTRR_DEF_TYPE: u32 = 0x2FF;
pub const IA32_MC0_CTL: u32 = 0x400;
pub const IA32_XSS: u32 = 0xDA0;
pub const IA32_EFER: u32 = 0xC000_0080;
pub const IA32_STAR: u32 = 0xC000_0081;
pub const IA32_LSTAR: u32 = 0xC000_0082;
pub const IA32_CSTAR: u32 = 0xC000_0083;
pub const IA32_FMASK: u32 = 0xC000_0084;
pub const IA32_FS_BASE: u32 = 0xC000_0100;
pub const IA32_GS_BASE: u32 = 0xC000_0101;
pub const IA32_KERNEL_GS_BASE: u32 = 0xC000_0102;
pub const IA32_TSC_AUX: u32 = 0xC000_0103;
pub const AMD_SYSCFG: u32 = 0xC001_0010;
/// AMD top of memory below 4 GiB and above 4 GiB (with SYSCFG.MtrrTom2En).
pub const AMD_TOM: u32 = 0xC001_001A;
pub const AMD_TOM2: u32 = 0xC001_001D;
/// AMD Scalable MCA: bank i's registers at 0xC000_2000 + 0x10 * i (IPID at +5).
pub const AMD_SMCA_BASE: u32 = 0xC000_2000;

/// EFER's bits (SDM 2.2.1); LMA is only read, by ktests.
pub const EFER_SCE: u64 = 1 << 0;
pub const EFER_LME: u64 = 1 << 8;
pub const EFER_LMA: u64 = 1 << 10;
pub const EFER_NXE: u64 = 1 << 11;

/// Machine-check bank registers. Legacy layout (Intel, and AMD without SMCA): bank i at 0x400 + 4 * i, but
/// only for i < 32: 0x480 starts the VMX capability MSRs, so banks from 32 on have no legacy address. AMD
/// Scalable MCA (CPUID 0x8000_0007 EBX bit 3): bank i at 0xC000_2000 + 0x10 * i for every bank MCG_CAP reports.
pub const LEGACY_MCA_BANKS: u32 = 32;
/// Offsets of a bank's registers in both layouts (SMCA adds IPID at 5).
pub const MC_CTL: u32 = 0;
pub const MC_STATUS: u32 = 1;
pub const MC_ADDR: u32 = 2;
pub const MC_MISC: u32 = 3;
pub const SMCA_IPID: u32 = 5;

/// MSR number of register `reg` (`MC_CTL`..) of bank `bank`, `None` where the layout has no address for it.
pub const fn mc_reg(smca: bool, bank: u32, reg: u32) -> Option<u32> {
    if smca {
        if bank > 0xFF || reg > SMCA_IPID {
            return None;
        }
        Some(AMD_SMCA_BASE + 0x10 * bank + reg)
    } else {
        if bank >= LEGACY_MCA_BANKS || reg > MC_MISC {
            return None;
        }
        Some(IA32_MC0_CTL + 4 * bank + reg)
    }
}

/// MSRs that exist on every x86-64 CPU this kernel accepts (exposed to MCP `msr_read`). The rest of the read
/// list depends on CPUID (`ReadCaps`).
const READABLE: &[u32] = &[IA32_APIC_BASE, IA32_PAT, IA32_EFER, IA32_STAR, IA32_LSTAR, IA32_FMASK];

/// What decides which further MSRs exist on this CPU.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadCaps {
    /// CPUID MTRR: MTRRCAP and MTRR_DEF_TYPE.
    pub mtrr: bool,
    /// CPUID RDTSCP or RDPID: IA32_TSC_AUX.
    pub tsc_aux: bool,
    /// CPUID MCE and MCA: MCG_CAP, MCG_STATUS and the bank registers.
    pub mca: bool,
    /// MCG_CAP.Count.
    pub mca_banks: u32,
    /// AMD SMCA: bank registers at their SMCA addresses.
    pub smca: bool,
    /// AMD RAPL (CPUID 0x8000_0007 EDX bit 14): the energy MSRs.
    pub rapl: bool,
    /// TSC-deadline timer: IA32_TSC_DEADLINE.
    pub tsc_deadline: bool,
    /// Intel RAPL by model (`intel_rapl_model`): the Intel energy MSRs.
    pub intel_rapl: bool,
    /// CPUID `hwp` on Intel (`intel_hwp`): IA32_PM_ENABLE.
    pub hwp: bool,
    /// IA32_PM_ENABLE bit 0 (HWP switched on): IA32_HWP_CAPABILITIES and IA32_HWP_REQUEST.
    pub hwp_enabled: bool,
    /// CPUID `spec_ctrl` on Intel: IA32_SPEC_CTRL.
    pub spec_ctrl: bool,
    /// CPUID `arch_capabilities` on Intel: IA32_ARCH_CAPABILITIES.
    pub arch_caps: bool,
    /// FD-1 measuring build only: which of its extra clock and C-state MSRs exist.
    #[cfg(bitsos_fd_measure)]
    pub fd: FdMsrs,
}

/// FD-1 measuring build: each group of its extra MSRs on its own CPUID evidence (`read` has no fault recovery,
/// so an MSR the CPU lacks would #GP the kernel).
#[cfg(bitsos_fd_measure)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FdMsrs {
    /// CPUID.6:ECX bit 0: APERF/MPERF (0xE7/0xE8).
    pub aperfmperf: bool,
    /// AMD and CPUID 0x8000_0008 EBX bit 27 (Linux X86_FEATURE_CPPC, amd-pstate): CPPC MSRs 0xC001_02B0..B4.
    pub amd_cppc: bool,
    /// AMD family 0x17 and later: HWCR, P-state limit/control/status/definitions, C-state base address.
    pub amd_zen: bool,
}

#[cfg(bitsos_fd_measure)]
impl FdMsrs {
    pub fn live() -> Self {
        use crate::cpu::cpuid;
        let max = cpuid(0, 0).eax;
        let max_ext = cpuid(0x8000_0000, 0).eax;
        let amd = crate::cpu::detect().amd;
        let (family, _, _) = crate::cpu::decode_fms(cpuid(1, 0).eax);
        FdMsrs {
            aperfmperf: max >= 6 && cpuid(6, 0).ecx & 1 != 0,
            amd_cppc: amd && max_ext >= 0x8000_0008 && cpuid(0x8000_0008, 0).ebx & (1 << 27) != 0,
            amd_zen: amd && family >= 0x17,
        }
    }
}

/// Intel client models whose RAPL MSRs (0x606, 0x611, 0x639) exist: the hybrid generations from Linux's model
/// list (linux-6.6/arch/x86/events/rapl.c:805-814 (Linux 7.3.1 differs: linux-7.3.1/arch/x86/events/rapl.c:875-888,
/// see plan/spec/linux7-differences.md): Alder, Raptor, Meteor Lake) plus Arrow Lake (0xC5/0xC6,
/// linux-7.3.1/arch/x86/include/asm/intel-family.h:148-149; the Gaming-PC's 265K is 0xC6 and its Linux shows
/// `intel-rapl:0`). Intel has no CPUID bit for RAPL and `read` has no fault recovery, so unknown models and every
/// guest (CPUID `hypervisor`: KVM passes the host model through but #GPs on these MSRs) get no.
const INTEL_RAPL_MODELS: &[u32] = &[0x97, 0x9A, 0xAA, 0xAC, 0xB7, 0xBA, 0xBF, 0xC5, 0xC6];

/// Whether this CPU is one of `INTEL_RAPL_MODELS` on bare metal (pure; host-tested).
pub fn intel_rapl_model(v: &crate::cpu::CpuidView) -> bool {
    let eax = v.get(1, 0).eax;
    let family = (eax >> 8) & 0xF;
    let model = ((eax >> 4) & 0xF) | ((eax >> 12) & 0xF0);
    is_intel(v) && family == 6 && !v.has("hypervisor") && INTEL_RAPL_MODELS.contains(&model)
}

/// Whether HWP is switched on (IA32_PM_ENABLE bit 0), read with `read` only when CPUID says `hwp` (pure;
/// host-tested). The HWP MSRs other than PM_ENABLE #GP while it is clear (SDM Vol. 3B 15.4.2).
pub fn hwp_enabled(v: &crate::cpu::CpuidView, read: &mut dyn FnMut(u32) -> u64) -> bool {
    intel_hwp(v) && read(IA32_PM_ENABLE) & 1 != 0
}

/// CPUID `hwp` on a GenuineIntel CPU on bare metal: the HWP MSRs are Intel-only, a set leaf-6 bit 7 on another vendor
/// (reserved there) must not open them, and a hypervisor that showed the bit would still have no such MSRs.
pub fn intel_hwp(v: &crate::cpu::CpuidView) -> bool {
    is_intel(v) && v.has("hwp") && !v.has("hypervisor")
}

pub(crate) fn is_amd(v: &crate::cpu::CpuidView) -> bool {
    let vendor = v.get(0, 0);
    vendor.ebx == u32::from_le_bytes(*b"Auth") && vendor.ecx == u32::from_le_bytes(*b"cAMD")
}

pub(crate) fn is_intel(v: &crate::cpu::CpuidView) -> bool {
    let vendor = v.get(0, 0);
    vendor.ebx == u32::from_le_bytes(*b"Genu") && vendor.ecx == u32::from_le_bytes(*b"ntel")
}

impl ReadCaps {
    pub fn live() -> Self {
        let v = crate::cpu::live();
        let mca = v.has("mca") && v.has("mce");
        // GP-CPU audit: `smca` and `rapl` are AMD's bits in a leaf Intel keeps reserved; they open AMD MSRs.
        let amd = is_amd(&v);
        ReadCaps {
            mtrr: v.has("mtrr"),
            tsc_aux: v.has("rdtscp") || v.has("rdpid"),
            mca,
            mca_banks: if mca { (read(IA32_MCG_CAP) & 0xFF) as u32 } else { 0 },
            smca: amd && mca && v.has("smca"),
            rapl: amd && v.has("rapl"),
            tsc_deadline: v.has("tsc_deadline_timer"),
            intel_rapl: intel_rapl_model(&v),
            hwp: intel_hwp(&v),
            hwp_enabled: hwp_enabled(&v, &mut |m| try_read(m).unwrap_or(0)),
            spec_ctrl: is_intel(&v) && v.has("spec_ctrl"),
            arch_caps: is_intel(&v) && v.has("arch_capabilities"),
            #[cfg(bitsos_fd_measure)]
            fd: FdMsrs::live(),
        }
    }
}

/// Whether reading `msr` is safe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    No,
    Yes,
    /// MCi_ADDR and MCi_MISC may be unimplemented (rdmsr then #GPs, SDM Vol. 3B 16.3.2.3/4): readable only
    /// while the bank's STATUS (`status`) has `valid_bit` (ADDRV or MISCV) set.
    IfStatus { status: u32, valid_bit: u64 },
}

/// Whether `msr` may be read on a CPU with `caps` (pure; host-tested).
pub fn access(msr: u32, caps: &ReadCaps) -> Access {
    let yes = |b: bool| if b { Access::Yes } else { Access::No };
    if READABLE.contains(&msr) {
        return Access::Yes;
    }
    match msr {
        IA32_MTRRCAP | IA32_MTRR_DEF_TYPE => return yes(caps.mtrr),
        IA32_TSC_AUX => return yes(caps.tsc_aux),
        IA32_MCG_CAP | IA32_MCG_STATUS => return yes(caps.mca),
        AMD_RAPL_POWER_UNIT | AMD_CORE_ENERGY_STATUS | AMD_PKG_ENERGY_STATUS => return yes(caps.rapl),
        IA32_TSC_DEADLINE => return yes(caps.tsc_deadline),
        INTEL_RAPL_POWER_UNIT | INTEL_PKG_ENERGY_STATUS | INTEL_PP0_ENERGY_STATUS => return yes(caps.intel_rapl),
        IA32_PM_ENABLE => return yes(caps.hwp),
        IA32_HWP_CAPABILITIES | IA32_HWP_REQUEST => return yes(caps.hwp && caps.hwp_enabled),
        IA32_SPEC_CTRL => return yes(caps.spec_ctrl),
        IA32_ARCH_CAPABILITIES => return yes(caps.arch_caps),
        // FD-1 measuring build only: APERF/MPERF, the AMD Zen clock and C-state registers (HWCR, P-state limit,
        // control, status and definitions, C-state base address) and CPPC (capabilities/enable/request/status).
        #[cfg(bitsos_fd_measure)]
        0xE7 | 0xE8 => return yes(caps.fd.aperfmperf),
        #[cfg(bitsos_fd_measure)]
        0xC001_0015 | 0xC001_0061..=0xC001_006B | 0xC001_0073 => return yes(caps.fd.amd_zen),
        #[cfg(bitsos_fd_measure)]
        0xC001_02B0..=0xC001_02B4 => return yes(caps.fd.amd_cppc),
        _ => {}
    }
    if !caps.mca {
        return Access::No;
    }
    let (base, stride) = if caps.smca { (AMD_SMCA_BASE, 0x10) } else { (IA32_MC0_CTL, 4) };
    let Some(off) = msr.checked_sub(base) else { return Access::No };
    let (bank, reg) = (off / stride, off % stride);
    let Some(status) = mc_reg(caps.smca, bank, MC_STATUS) else { return Access::No };
    if bank >= caps.mca_banks {
        return Access::No;
    }
    match reg {
        MC_CTL | MC_STATUS => Access::Yes,
        MC_ADDR => Access::IfStatus { status, valid_bit: crate::cpu::MCI_STATUS_ADDRV },
        MC_MISC => Access::IfStatus { status, valid_bit: crate::cpu::MCI_STATUS_MISCV },
        SMCA_IPID if caps.smca => Access::Yes,
        _ => Access::No,
    }
}

#[cfg(target_os = "none")]
pub fn read(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: callers pass architectural MSRs that exist on every CPU this kernel accepts (CP checks CPUID
    // before using optional ones); rdmsr has no memory effects.
    unsafe { core::arch::asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) };
    (hi as u64) << 32 | lo as u64
}

#[cfg(target_os = "none")]
pub fn write(msr: u32, value: u64) {
    // SAFETY: only hal-internal code and the CP/SC/AB owners call this with architectural MSRs and values
    // they validated (the trusted base reviews every caller).
    unsafe {
        core::arch::asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32,
            options(nostack, preserves_flags))
    };
}

#[cfg(not(target_os = "none"))]
pub fn read(_msr: u32) -> u64 {
    0
}
#[cfg(not(target_os = "none"))]
pub fn write(_msr: u32, _value: u64) {}

/// Reads an MSR that may not exist: `None` when the read raised #GP (GP-CPU: Intel registers with no CPUID bit,
/// such as the package C-state limit or TjMax, on a machine nobody has booted yet). The one `rdmsr` this is built
/// on has a fixed address, and the kernel's #GP path resumes behind it (`fault_fixup`); every other `rdmsr` still
/// panics on a fault, so `read` stays for registers CPUID vouches for. Any context; the answer is this CPU's.
#[cfg(target_os = "none")]
pub fn try_read(msr: u32) -> Option<u64> {
    let mut v = 0u64;
    // SAFETY: the routine only executes rdmsr and stores eight bytes through the pointer to `v`; a #GP at its
    // rdmsr is turned into a 0 return by `fault_fixup`, with no other effect.
    let ok = unsafe { hal_rdmsr_safe(msr, &mut v) };
    if ok == 0 {
        FAULTS.note(msr);
        return None;
    }
    Some(v)
}

/// On the host `read` answers 0 for every register and nothing faults; this agrees with it, so host tests of the
/// callers see what they saw when those called `read`.
#[cfg(not(target_os = "none"))]
pub fn try_read(msr: u32) -> Option<u64> {
    Some(read(msr))
}

/// Writes an MSR that may not exist or may refuse the value: false when the write raised #GP (nothing was written
/// then). For Intel registers only a bare machine has (HWP, SPEC_CTRL bits), so that a CPU nobody has booted yet
/// answers "failed" in the log instead of ending the boot. The same fixed-site rule as `try_read`.
#[cfg(target_os = "none")]
pub fn try_write(msr: u32, value: u64) -> bool {
    // SAFETY: the routine only executes wrmsr with the caller's register and value (the callers are the trusted
    // base's, as for `write`); a #GP at it is turned into a 0 return by `fault_fixup`.
    let ok = unsafe { hal_wrmsr_safe(msr, value) } != 0;
    if !ok {
        FAULTS.note(msr);
    }
    ok
}

/// On the host, as `write`: nothing happens and nothing faults.
#[cfg(not(target_os = "none"))]
pub fn try_write(msr: u32, value: u64) -> bool {
    write(msr, value);
    true
}

/// Which registers refused a fault-safe access. A swallowed #GP must not be a silent one: on a machine nobody has
/// booted, the boot log, `hw_info` and the screen report name each register that faulted, so one stick round tells
/// which it was. Atomics only: `note` runs before the heap exists and inside interrupts (the frequency sampler).
pub struct FaultLog {
    count: AtomicU64,
    /// Distinct registers in the order they first faulted: 0 = free, else the register number with bit 32 set.
    slots: [AtomicU64; FaultLog::SLOTS],
    /// A register faulted that found no free slot.
    more: AtomicU64,
}

/// A copy of the `FaultLog` (the registers in first-fault order).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    pub count: u64,
    pub registers: [u32; FaultLog::SLOTS],
    pub distinct: usize,
    /// More distinct registers faulted than the list holds.
    pub more: bool,
}

impl FaultLog {
    pub const SLOTS: usize = 8;
    const TAKEN: u64 = 1 << 32;

    pub const fn new() -> Self {
        Self { count: AtomicU64::new(0), slots: [const { AtomicU64::new(0) }; Self::SLOTS], more: AtomicU64::new(0) }
    }

    pub fn note(&self, msr: u32) {
        self.count.fetch_add(1, Ordering::Relaxed);
        let key = u64::from(msr) | Self::TAKEN;
        for slot in &self.slots {
            match slot.compare_exchange(0, key, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return,
                Err(held) if held == key => return,
                Err(_) => {}
            }
        }
        self.more.store(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> Faults {
        let mut f = Faults { count: self.count.load(Ordering::Relaxed), more: self.more.load(Ordering::Relaxed) != 0, ..Faults::default() };
        for slot in &self.slots {
            let v = slot.load(Ordering::Relaxed);
            if v == 0 {
                break;
            }
            f.registers[f.distinct] = v as u32;
            f.distinct += 1;
        }
        f
    }
}

impl Default for FaultLog {
    fn default() -> Self {
        Self::new()
    }
}

impl Faults {
    pub fn registers(&self) -> &[u32] {
        &self.registers[..self.distinct]
    }
}

/// `count=3 registers=0xe2,0x48` (`registers=none` without a fault, `,more` behind a full list): the form of the
/// boot event, `hw_info` and the screen report.
impl core::fmt::Display for Faults {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "count={} registers=", self.count)?;
        if self.distinct == 0 {
            return f.write_str("none");
        }
        for (i, r) in self.registers().iter().enumerate() {
            write!(f, "{}{r:#x}", if i == 0 { "" } else { "," })?;
        }
        if self.more { f.write_str(",more") } else { Ok(()) }
    }
}

static FAULTS: FaultLog = FaultLog::new();

/// How many `try_read`s and `try_write`s faulted (ktests).
/// Ktest seam: used by platform's ktests.
pub fn try_read_faults() -> u64 {
    FAULTS.count.load(Ordering::Relaxed)
}

/// Every fault a `try_read` or `try_write` absorbed since boot, with the registers (boot report, `hw_info`, the
/// screen report of wave B10).
pub fn faults() -> Faults {
    FAULTS.snapshot()
}

/// The #GP path's first question (`idt::hal_kernel_trap`): a fault at `try_read`'s `rdmsr` in kernel mode goes on
/// at its "absent" return. True when the frame was redirected. Nothing else is ever resumed here.
pub(crate) fn fault_fixup(rip: &mut u64, cs: u64) -> bool {
    if cs & 3 != 0 {
        return false;
    }
    for (site, landing) in [try_read_site(), try_write_site()] {
        if site != 0 && *rip == site {
            *rip = landing;
            return true;
        }
    }
    false
}

/// (address of `try_write`'s `wrmsr`, address it resumes at after a #GP); zeros on the host.
pub fn try_write_site() -> (u64, u64) {
    #[cfg(target_os = "none")]
    {
        (&raw const hal_wrmsr_safe_insn as u64, &raw const hal_wrmsr_safe_fault as u64)
    }
    #[cfg(not(target_os = "none"))]
    {
        (0, 0)
    }
}

/// (address of `try_read`'s `rdmsr`, address it resumes at after a #GP); zeros on the host.
pub fn try_read_site() -> (u64, u64) {
    #[cfg(target_os = "none")]
    {
        (&raw const hal_rdmsr_safe_insn as u64, &raw const hal_rdmsr_safe_fault as u64)
    }
    #[cfg(not(target_os = "none"))]
    {
        (0, 0)
    }
}

#[cfg(target_os = "none")]
unsafe extern "C" {
    static hal_rdmsr_safe_insn: u8;
    static hal_rdmsr_safe_fault: u8;
    static hal_wrmsr_safe_insn: u8;
    static hal_wrmsr_safe_fault: u8;
    fn hal_rdmsr_safe(msr: u32, out: *mut u64) -> u64;
    fn hal_wrmsr_safe(msr: u32, value: u64) -> u64;
}

#[cfg(target_os = "none")]
core::arch::global_asm!(
    r#"
    .text
    .p2align 4
    # (msr in edi, out in rsi): rax = 1 and *out = the value, or rax = 0 when the rdmsr raised #GP.
    .global hal_rdmsr_safe
hal_rdmsr_safe:
    movl %edi, %ecx
    .global hal_rdmsr_safe_insn
hal_rdmsr_safe_insn:
    rdmsr
    shlq $32, %rdx
    movl %eax, %eax
    orq %rdx, %rax
    movq %rax, (%rsi)
    movl $1, %eax
    ret
    .global hal_rdmsr_safe_fault
hal_rdmsr_safe_fault:
    xorl %eax, %eax
    ret

    .p2align 4
    # (msr in edi, value in rsi): rax = 1 when written, 0 when the wrmsr raised #GP.
    .global hal_wrmsr_safe
hal_wrmsr_safe:
    movl %edi, %ecx
    movl %esi, %eax
    movq %rsi, %rdx
    shrq $32, %rdx
    .global hal_wrmsr_safe_insn
hal_wrmsr_safe_insn:
    wrmsr
    movl $1, %eax
    ret
    .global hal_wrmsr_safe_fault
hal_wrmsr_safe_fault:
    xorl %eax, %eax
    ret
"#,
    options(att_syntax)
);

/// For MCP `msr_read` (input from the network): refuses MSRs that might not exist instead of faulting. Interrupts stay
/// off from the check to the read: HWP state is per CPU (a CPU can be left without it), and a thread moved in between
/// would read on a CPU nobody checked, where the #GP cannot be recovered.
pub fn read_checked(msr: u32) -> Option<u64> {
    let _irq = crate::cpu::IrqGuard::new();
    // GP-CPU: the list decides, and the read itself is fault-safe on top. Several entries rest on a model list or on
    // a state another CPU set (Intel RAPL, HWP); should one be wrong on a machine nobody has booted, the answer is
    // "refused", as for an MSR that is not on the list.
    match access(msr, &ReadCaps::live()) {
        Access::No => None,
        Access::Yes => try_read(msr),
        Access::IfStatus { status, valid_bit } => (try_read(status)? & valid_bit != 0).then(|| try_read(msr)).flatten(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A swallowed fault names its register: each distinct one once, in first-fault order, every fault counted.
    #[test]
    fn fault_log_names_the_registers() {
        extern crate alloc;
        use alloc::string::ToString;
        let log = FaultLog::new();
        assert_eq!(log.snapshot(), Faults::default());
        assert_eq!(log.snapshot().to_string(), "count=0 registers=none");
        // MSR 0 is a register too (its slot is not "free").
        for m in [0xE2, IA32_SPEC_CTRL, 0xE2, 0, IA32_SPEC_CTRL, 0xE8] {
            log.note(m);
        }
        let f = log.snapshot();
        assert_eq!((f.count, f.registers(), f.more), (6, &[0xE2, 0x48, 0, 0xE8][..], false));
        assert_eq!(f.to_string(), "count=6 registers=0xe2,0x48,0x0,0xe8");
        // The list is full after eight: the count goes on, the text says there were more.
        for m in 0x700..0x700 + 5 {
            log.note(m);
        }
        let f = log.snapshot();
        assert_eq!((f.count, f.distinct, f.more), (11, FaultLog::SLOTS, true));
        assert_eq!(f.registers()[4..], [0x700, 0x701, 0x702, 0x703]);
        assert!(f.to_string().ends_with(",0x703,more"), "{f}");
        log.note(0xE2);
        assert_eq!(log.snapshot().count, 12);
        // On the host nothing faults, so the kernel's own log stays empty whatever ran before.
        assert_eq!(try_read(0x8000_0000), Some(0));
        assert_eq!(faults().count, try_read_faults());
    }

    fn legacy(bank: u32, reg: u32) -> u32 {
        mc_reg(false, bank, reg).unwrap()
    }

    #[test]
    fn bank_registers() {
        assert_eq!((legacy(0, MC_CTL), legacy(0, MC_STATUS), legacy(0, MC_ADDR), legacy(0, MC_MISC)), (0x400, 0x401, 0x402, 0x403));
        assert_eq!(legacy(5, MC_STATUS), 0x415);
        assert_eq!(mc_reg(true, 2, SMCA_IPID), Some(0xC000_2025));
    }

    #[test]
    fn readable_list() {
        let none = ReadCaps::default();
        let intel = ReadCaps { mtrr: true, tsc_aux: true, mca: true, mca_banks: 10, smca: false, ..Default::default() };
        assert_eq!(access(IA32_PAT, &none), Access::Yes);
        assert_eq!(access(IA32_MCG_CAP, &none), Access::No, "no MCA, no MCG_CAP");
        assert_eq!(access(IA32_TSC_AUX, &none), Access::No, "TSC_AUX needs RDTSCP or RDPID");
        assert_eq!(access(IA32_MTRRCAP, &none), Access::No, "MTRRCAP needs CPUID MTRR");
        assert_eq!(access(IA32_TSC_AUX, &intel), Access::Yes);
        assert_eq!(access(IA32_MCG_CAP, &intel), Access::Yes);
        assert_eq!(access(legacy(9, MC_CTL), &intel), Access::Yes);
        assert_eq!(access(legacy(9, MC_STATUS), &intel), Access::Yes);
        assert_eq!(access(legacy(9, MC_ADDR), &intel), Access::IfStatus { status: legacy(9, MC_STATUS), valid_bit: crate::cpu::MCI_STATUS_ADDRV });
        assert_eq!(access(legacy(9, MC_MISC), &intel), Access::IfStatus { status: legacy(9, MC_STATUS), valid_bit: crate::cpu::MCI_STATUS_MISCV });
        assert_eq!(access(IA32_MC0_CTL + 4 * 10, &intel), Access::No, "bank 10 does not exist with 10 banks");
        assert_eq!(access(0x10, &intel), Access::No, "TSC is not on the list");
        assert_eq!(access(AMD_SYSCFG, &intel), Access::No);
        assert_eq!(access(AMD_PKG_ENERGY_STATUS, &intel), Access::No, "RAPL energy needs CPUID rapl");
        assert_eq!(access(IA32_TSC_DEADLINE, &intel), Access::No);
        let zen4 = ReadCaps { rapl: true, ..Default::default() };
        for m in [AMD_RAPL_POWER_UNIT, AMD_CORE_ENERGY_STATUS, AMD_PKG_ENERGY_STATUS] {
            assert_eq!(access(m, &zen4), Access::Yes);
        }
        assert_eq!(access(IA32_TSC_DEADLINE, &ReadCaps { tsc_deadline: true, ..Default::default() }), Access::Yes);
        let hwp_msrs = [IA32_PM_ENABLE, IA32_HWP_CAPABILITIES, IA32_HWP_REQUEST, IA32_SPEC_CTRL, IA32_ARCH_CAPABILITIES];
        for m in [INTEL_RAPL_POWER_UNIT, INTEL_PKG_ENERGY_STATUS, INTEL_PP0_ENERGY_STATUS].into_iter().chain(hwp_msrs) {
            assert_eq!(access(m, &zen4), Access::No, "{m:#x}: Intel-only");
            assert_eq!(access(m, &intel), Access::No, "{m:#x}: needs the model or CPUID hwp");
        }
        // CPUID hwp but HWP left off by the firmware: PM_ENABLE yes, the capabilities #GP.
        let hwp_off = ReadCaps { hwp: true, ..intel };
        assert_eq!(access(IA32_PM_ENABLE, &hwp_off), Access::Yes);
        assert_eq!(access(IA32_HWP_CAPABILITIES, &hwp_off), Access::No, "HWP MSRs #GP until PM_ENABLE bit 0");
        assert_eq!(access(IA32_HWP_REQUEST, &hwp_off), Access::No, "HWP MSRs #GP until PM_ENABLE bit 0");
        assert_eq!(access(IA32_HWP_CAPABILITIES, &ReadCaps { hwp_enabled: true, ..intel }), Access::No);
        let arl = ReadCaps { intel_rapl: true, hwp: true, hwp_enabled: true, spec_ctrl: true, arch_caps: true, ..intel };
        for m in [INTEL_RAPL_POWER_UNIT, INTEL_PKG_ENERGY_STATUS, INTEL_PP0_ENERGY_STATUS].into_iter().chain(hwp_msrs) {
            assert_eq!(access(m, &arl), Access::Yes);
        }
        assert_eq!(access(0x64D, &arl), Access::No, "PSys stays off the list");
        assert_eq!(access(AMD_SYSCFG, &arl), Access::No);
    }

    #[test]
    fn many_banks_stop_at_the_legacy_range() {
        let big = ReadCaps { mtrr: true, tsc_aux: true, mca: true, mca_banks: 64, smca: false, ..Default::default() };
        assert_eq!(access(0x47D, &big), Access::Yes, "bank 31 status");
        assert_eq!(access(0x480, &big), Access::No, "IA32_VMX_BASIC is not bank 32");
        assert_eq!(access(0x48F, &big), Access::No);
        assert_eq!(mc_reg(false, 32, MC_STATUS), None);
        assert_eq!(mc_reg(false, 3, SMCA_IPID), None, "no IPID in the legacy layout");
    }

    #[test]
    fn smca_layout() {
        let amd = ReadCaps { mtrr: true, tsc_aux: true, mca: true, mca_banks: 40, smca: true, ..Default::default() };
        assert_eq!(mc_reg(true, 2, MC_STATUS), Some(0xC000_2021));
        assert_eq!(access(0xC000_2021 + 0x10 * 37, &amd), Access::Yes, "bank 38 of 40");
        assert_eq!(access(AMD_SMCA_BASE + 0x10 * 39 + SMCA_IPID, &amd), Access::Yes);
        assert_eq!(access(AMD_SMCA_BASE + 0x10 * 40, &amd), Access::No);
        assert_eq!(access(AMD_SMCA_BASE + 0x10 * 3 + 2, &amd), Access::IfStatus { status: AMD_SMCA_BASE + 0x31, valid_bit: crate::cpu::MCI_STATUS_ADDRV });
        assert_eq!(access(AMD_SMCA_BASE + 4, &amd), Access::No, "MCA_CONFIG is not on the list");
        assert_eq!(access(legacy(1, MC_STATUS), &amd), Access::No, "SMCA CPUs are read at their SMCA addresses");
    }

    /// FD-1's extra MSRs: never on `rapl` alone (Zen 2 has RAPL but no MSR CPPC; guests often lack APERF/MPERF).
    #[test]
    fn fd_measure_msrs_need_their_own_cpuid_bits() {
        let rapl_only = ReadCaps { rapl: true, ..Default::default() };
        for m in [0xE7, 0xE8, 0xC001_0015, 0xC001_0061, 0xC001_006B, 0xC001_0073, 0xC001_02B0, 0xC001_02B4] {
            assert_eq!(access(m, &rapl_only), Access::No, "{m:#x} with rapl only");
        }
        #[cfg(bitsos_fd_measure)]
        {
            let zen2 = ReadCaps { rapl: true, fd: FdMsrs { aperfmperf: true, amd_cppc: false, amd_zen: true }, ..Default::default() };
            assert_eq!(access(0xC001_02B0, &zen2), Access::No, "no MSR CPPC");
            assert_eq!(access(0xC001_0063, &zen2), Access::Yes);
            assert_eq!(access(0xE7, &zen2), Access::Yes);
            let guest = ReadCaps { fd: FdMsrs { aperfmperf: false, amd_cppc: true, amd_zen: true }, ..Default::default() };
            assert_eq!(access(0xE8, &guest), Access::No, "no APERF/MPERF");
            assert_eq!(access(0xC001_02B3, &guest), Access::Yes);
            let intel = ReadCaps { fd: FdMsrs { aperfmperf: true, amd_cppc: false, amd_zen: false }, ..Default::default() };
            assert_eq!(access(0xC001_0015, &intel), Access::No, "AMD Zen MSRs only on AMD family 0x17+");
        }
    }
}

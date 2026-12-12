//! The two speculation bugs whose state `PR_GET_SPECULATION_CTRL` reports, decided as Linux 7.3.1 decides them at
//! boot (linux-7.3.1/arch/x86/kernel/cpu/common.c:1466 `cpu_set_bug_bits`): X86_BUG_SPECTRE_V2 and
//! X86_BUG_SPEC_STORE_BYPASS, from the vendor, family and model rows of `cpu_vuln_whitelist` (common.c:1182-1246)
//! that carry NO_SPECULATION, NO_SPECTRE_V2 or NO_SSB, IA32_ARCH_CAPABILITIES' SSB_NO and AMD's CPUID SSB_NO.
//!
//! Rows left out of the table: family 4 of every vendor and family 5 of Centaur, Intel, NSC and Vortex, and
//! Vortex's family 6 (common.c:1183-1188): none of those CPUs has long mode, so this kernel never runs on one.
//! Linux takes the first row that matches (`x86_match_cpu`), which matters only for AMD: families 0x0F-0x12 have
//! NO_SSB, every later family the FAMILY_ANY row without it.

use super::CpuidView;

/// CPUID 0x80000008 EBX bit 26 (`X86_FEATURE_AMD_SSB_NO`, cpufeatures.h:357).
const AMD_SSB_NO: u32 = 1 << 26;
/// IA32_ARCH_CAPABILITIES bit 4 (`ARCH_CAP_SSB_NO`, msr-index.h:132).
const ARCH_CAP_SSB_NO: u64 = 1 << 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpecBugs {
    pub spectre_v2: bool,
    pub store_bypass: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Free {
    /// NO_SPECULATION: no speculation bug at all.
    All,
    /// NO_SSB.
    StoreBypass,
    /// NO_SPECTRE_V2.
    SpectreV2,
    /// A row that names neither (AMD and Hygon from family 0x13).
    Neither,
}

/// Intel family 6 rows (intel-family.h: Saltwell 0x36/0x35/0x27, Bonnell 0x1C/0x26; Silvermont 0x37/0x4D/0x4A/
/// 0x5A, Airmont 0x4C/0x75, Knights Landing 0x57, Knights Mill 0x85, Yonah 0x0E). No family 6 row has NO_SPECTRE_V2.
const INTEL6: &[(u32, Free)] = &[
    (0x36, Free::All),
    (0x35, Free::All),
    (0x27, Free::All),
    (0x1C, Free::All),
    (0x26, Free::All),
    (0x37, Free::StoreBypass),
    (0x4D, Free::StoreBypass),
    (0x4A, Free::StoreBypass),
    (0x4C, Free::StoreBypass),
    (0x57, Free::StoreBypass),
    (0x85, Free::StoreBypass),
    (0x0E, Free::StoreBypass),
    (0x5A, Free::StoreBypass),
    (0x75, Free::StoreBypass),
];

fn vendor_is(v: &CpuidView, name: &[u8; 12]) -> bool {
    let r = v.get(0, 0);
    let word = |i: usize| u32::from_le_bytes([name[i], name[i + 1], name[i + 2], name[i + 3]]);
    (r.ebx, r.edx, r.ecx) == (word(0), word(4), word(8))
}

/// The first whitelist row that matches this CPU, as far as these two bugs care.
fn row(v: &CpuidView) -> Option<Free> {
    let (family, model, _) = super::decode_fms(v.get(1, 0).eax);
    if vendor_is(v, b"GenuineIntel") {
        return (family == 6).then(|| INTEL6.iter().find(|(m, _)| *m == model).map(|(_, f)| *f)).flatten();
    }
    if vendor_is(v, b"AuthenticAMD") {
        return Some(if (0x0F..=0x12).contains(&family) { Free::StoreBypass } else { Free::Neither });
    }
    if vendor_is(v, b"HygonGenuine") {
        return Some(Free::Neither);
    }
    if (vendor_is(v, b"CentaurHauls") || vendor_is(v, b"  Shanghai  ")) && family == 7 {
        return Some(Free::SpectreV2);
    }
    None
}

/// The bugs Linux would set for the CPU `v` describes. `read` is asked only for IA32_ARCH_CAPABILITIES and only
/// where CPUID promises it (Linux reads 0 otherwise, `x86_read_arch_cap_msr`). Pure.
pub fn spec_bugs(v: &CpuidView, read: &mut dyn FnMut(u32) -> u64) -> SpecBugs {
    let free = row(v);
    if free == Some(Free::All) {
        return SpecBugs { spectre_v2: false, store_bypass: false };
    }
    let caps = if v.has("arch_capabilities") { read(crate::msr::IA32_ARCH_CAPABILITIES) } else { 0 };
    let amd_ssb_no = v.get(0x8000_0008, 0).ebx & AMD_SSB_NO != 0;
    SpecBugs {
        spectre_v2: free != Some(Free::SpectreV2),
        store_bypass: free != Some(Free::StoreBypass) && caps & ARCH_CAP_SSB_NO == 0 && !amd_ssb_no,
    }
}

/// The bugs of the CPU this code runs on (a failed read of the MSR is counted by `msr::try_read` and reads 0, as
/// Linux's `rdmsrq` does after its warning).
pub fn live() -> SpecBugs {
    spec_bugs(&super::live(), &mut |m| crate::msr::try_read(m).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::super::{CpuidResult, real_265k};
    use super::*;
    use alloc::collections::BTreeMap;

    fn table(vendor: &[u8; 12], eax1: u32, ext8_ebx: u32, arch_caps: bool) -> BTreeMap<(u32, u32), CpuidResult> {
        let w = |i: usize| u32::from_le_bytes([vendor[i], vendor[i + 1], vendor[i + 2], vendor[i + 3]]);
        let mut t = BTreeMap::new();
        t.insert((0, 0), CpuidResult { eax: 7, ebx: w(0), ecx: w(8), edx: w(4) });
        t.insert((1, 0), CpuidResult { eax: eax1, ..Default::default() });
        t.insert((7, 0), CpuidResult { edx: if arch_caps { 1 << 29 } else { 0 }, ..Default::default() });
        t.insert((0x8000_0000, 0), CpuidResult { eax: 0x8000_0008, ..Default::default() });
        t.insert((0x8000_0008, 0), CpuidResult { ebx: ext8_ebx, ..Default::default() });
        t
    }

    fn bugs(t: &BTreeMap<(u32, u32), CpuidResult>, caps: Option<u64>) -> SpecBugs {
        let g = |l: u32, s: u32| t.get(&(l, s)).copied().unwrap_or_default();
        spec_bugs(&CpuidView::new(&g), &mut |m| {
            assert_eq!(m, crate::msr::IA32_ARCH_CAPABILITIES);
            caps.expect("the MSR was asked although CPUID does not promise it")
        })
    }

    const BOTH: SpecBugs = SpecBugs { spectre_v2: true, store_bypass: true };

    #[test]
    fn the_265k_has_both_bugs_as_its_linux_says() {
        // This host's Linux: spec_store_bypass "Mitigation: Speculative Store Bypass disabled via prctl" and
        // spectre_v2 "Mitigation: Enhanced / Automatic IBRS": both bugs set, so its ARCH_CAPABILITIES has
        // IBRS_ALL (bit 1) and not SSB_NO.
        let d = real_265k::cpu0();
        let g = d.getter();
        let got = spec_bugs(&CpuidView::new(&g), &mut |m| {
            assert_eq!(m, crate::msr::IA32_ARCH_CAPABILITIES);
            1 << 1
        });
        assert_eq!(got, BOTH);
        let with_ssb_no = spec_bugs(&CpuidView::new(&g), &mut |_| ARCH_CAP_SSB_NO);
        assert_eq!(with_ssb_no, SpecBugs { spectre_v2: true, store_bypass: false }, "ARCH_CAP_SSB_NO");
    }

    #[test]
    fn intel_rows_of_the_whitelist() {
        // Family 6 model 0x36 (Saltwell): no speculation bugs, and the MSR is not even asked.
        assert_eq!(bugs(&table(b"GenuineIntel", 0x0003_0661, 0, true), None), SpecBugs { spectre_v2: false, store_bypass: false });
        // Silvermont 0x37 and Yonah 0x0E: NO_SSB only.
        assert_eq!(bugs(&table(b"GenuineIntel", 0x0003_0673, 0, false), None), SpecBugs { spectre_v2: true, store_bypass: false });
        assert_eq!(bugs(&table(b"GenuineIntel", 0x0000_06E8, 0, false), None), SpecBugs { spectre_v2: true, store_bypass: false });
        // A model not on the list without ARCH_CAPABILITIES: both, nothing read.
        assert_eq!(bugs(&table(b"GenuineIntel", 0x0003_06A9, 0, false), None), BOTH);
    }

    #[test]
    fn amd_families_and_amd_ssb_no() {
        // Zen 4 (family 0x19 model 0x75, the Mini-PC): the FAMILY_ANY row, both bugs.
        assert_eq!(bugs(&table(b"AuthenticAMD", 0x00A7_0F52, 0, false), None), BOTH);
        assert_eq!(bugs(&table(b"AuthenticAMD", 0x00A7_0F52, AMD_SSB_NO, false), None), SpecBugs { spectre_v2: true, store_bypass: false });
        // Family 0x10: NO_SSB (the first matching row).
        assert_eq!(bugs(&table(b"AuthenticAMD", 0x0010_0F42, 0, false), None), SpecBugs { spectre_v2: true, store_bypass: false });
        assert_eq!(bugs(&table(b"HygonGenuine", 0x0090_0F01, 0, false), None), BOTH);
    }

    #[test]
    fn centaur_and_zhaoxin_family_7_have_no_spectre_v2() {
        assert_eq!(bugs(&table(b"CentaurHauls", 0x0000_07B0, 0, false), None), SpecBugs { spectre_v2: false, store_bypass: true });
        assert_eq!(bugs(&table(b"  Shanghai  ", 0x0000_07B0, 0, false), None), SpecBugs { spectre_v2: false, store_bypass: true });
        assert_eq!(bugs(&table(b"CentaurHauls", 0x0000_06F0, 0, false), None), BOTH, "family 6 has no row");
    }
}

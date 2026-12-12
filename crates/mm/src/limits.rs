//! What the calling program may still map (linux-7.3.1/mm/mmap.c:1348 `may_expand_vm`, include/linux/mm.h
//! `check_data_rlimit`) and whether it holds CAP_SYS_ADMIN (overcommit mode 2's admin reserve). Linux reads both
//! from `current`; here the syscall layer reads the caller's RLIMIT_AS and RLIMIT_DATA and passes them in
//! (`Caller`), and the process layer installs `set_admin_check` for the capability. The vDSO is the kernel's own
//! mapping and has no limit. Unlike Linux, exec's image and stack are not held to RLIMIT_AS and RLIMIT_DATA yet
//! (Linux maps them through `vm_mmap`, whose `may_expand_vm` reads the new program's limits): the loader maps
//! with `Caller::KERNEL` until Georg decides whether it passes the inherited limits.

use ksync::Once;

/// Linux `RLIM_INFINITY`.
pub const INFINITY: u64 = u64::MAX;
const PAGE_SHIFT: u32 = 12;

/// The caller's RLIMIT_AS (soft) and RLIMIT_DATA (soft, hard) in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caller {
    pub as_bytes: u64,
    pub data_bytes: u64,
    pub data_max: u64,
}

impl Caller {
    /// No limits (Linux's `INIT_RLIMITS` for both).
    pub const KERNEL: Caller = Caller { as_bytes: INFINITY, data_bytes: INFINITY, data_max: INFINITY };

    /// `may_expand_vm`: whether `npages` more fit RLIMIT_AS over `total_vm`, and, for a data mapping, RLIMIT_DATA
    /// over `data_vm` (with Linux's Valgrind exception: a soft limit of 0 lets the hard limit decide).
    pub fn may_expand(&self, total_vm: u64, data_vm: u64, npages: u64, data: bool) -> bool {
        if total_vm.saturating_add(npages) > self.as_bytes >> PAGE_SHIFT {
            return false;
        }
        if data && data_vm.saturating_add(npages) > self.data_bytes >> PAGE_SHIFT {
            return self.data_bytes == 0 && data_vm.saturating_add(npages) <= self.data_max >> PAGE_SHIFT;
        }
        true
    }

    /// `check_data_rlimit(rlimit(RLIMIT_DATA), new, start_brk, end_data, start_data)` of `brk`: whether a break
    /// at `new` keeps the heap plus the ELF data segment (`data_seg` = end_data - start_data) inside RLIMIT_DATA.
    pub fn brk_fits(&self, new: u64, start_brk: u64, data_seg: u64) -> bool {
        self.data_bytes == INFINITY || new.wrapping_sub(start_brk).wrapping_add(data_seg) <= self.data_bytes
    }
}

static ADMIN: Once<fn() -> bool> = Once::new();

/// The process layer's `capable(CAP_SYS_ADMIN)` of the calling thread (true in a kernel thread, as Linux's
/// kernel threads hold every capability).
pub fn set_admin_check(f: fn() -> bool) {
    ADMIN.get_or_init(|| f);
}

/// Whether the caller holds CAP_SYS_ADMIN; true before the hook is installed (only the kernel runs then).
pub fn current_admin() -> bool {
    ADMIN.get().is_none_or(|f| f())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    /// RLIMIT_AS counts every mapping: 512 pages pass, 513 are refused; the kernel's own mappings have no limit.
    #[test]
    fn address_space_limit_counts_every_mapping() {
        let c = Caller { as_bytes: 4 * MIB, ..Caller::KERNEL };
        assert!(c.may_expand(512, 0, 512, false) && !c.may_expand(512, 0, 513, false));
        assert!(Caller::KERNEL.may_expand(1 << 40, 1 << 40, 5, true));
    }

    /// RLIMIT_DATA refuses a private writable mapping past the limit and lets any size of a mapping that is not data through.
    #[test]
    fn data_limit_counts_data_mappings_only() {
        let c = Caller { data_bytes: MIB, ..Caller::KERNEL };
        assert!(c.may_expand(0, 200, 56, true) && !c.may_expand(0, 200, 57, true));
        assert!(c.may_expand(0, 200, 1 << 20, false), "not a data mapping");
    }

    /// A soft RLIMIT_DATA of 0 defers to the hard limit (Linux's exception for Valgrind); any other soft limit counts.
    #[test]
    fn valgrind_exception_lets_the_hard_limit_decide() {
        let c = Caller { data_bytes: 0, data_max: MIB, ..Caller::KERNEL };
        assert!(c.may_expand(0, 0, 256, true) && !c.may_expand(0, 0, 257, true));
        let c = Caller { data_bytes: 4096, data_max: MIB, ..Caller::KERNEL };
        assert!(!c.may_expand(0, 0, 2, true), "only a soft limit of 0 is excepted");
    }

    /// brk is refused once heap plus data segment pass RLIMIT_DATA by one byte; the kernel's brk has no limit.
    #[test]
    fn brk_counts_heap_and_data_segment() {
        let c = Caller { data_bytes: MIB, ..Caller::KERNEL };
        assert!(c.brk_fits(0x1000 + MIB - 0x2000, 0x1000, 0x2000) && !c.brk_fits(0x1001 + MIB - 0x2000, 0x1000, 0x2000));
        assert!(Caller::KERNEL.brk_fits(u64::MAX, 0, u64::MAX));
    }
}

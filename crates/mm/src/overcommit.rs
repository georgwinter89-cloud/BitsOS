//! The overcommit policy as Linux 7.3.1 (mm/util.c `__vm_enough_memory`, `vm_commit_limit` and the five
//! `vm.*` sysctls of `util_sysctl_table`; DECISIONS 01.12.2026 "R2 is lifted"). Mode 0 (OVERCOMMIT_GUESS, the
//! default) refuses only a single request larger than RAM (BitsOS has no swap); mode 1 (OVERCOMMIT_ALWAYS)
//! refuses nothing; mode 2 (OVERCOMMIT_NEVER) refuses once `Committed_AS` would reach the commit limit, RAM x
//! `overcommit_ratio` / 100 or `overcommit_kbytes`, less the admin reserve for callers without CAP_SYS_ADMIN and
//! the user reserve of the caller's address space. `Committed_AS` is counted in every mode (`commit`).
//!
//! The knobs are atomics written by the sysctl files and read on every charge; nothing here sleeps or locks.

use core::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};

pub const GUESS: u64 = 0;
pub const ALWAYS: u64 = 1;
pub const NEVER: u64 = 2;

const PAGE_KB: u64 = 4;

/// One reading of the knobs (`knobs()`), and the rule applied to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Knobs {
    pub mode: u64,
    /// `overcommit_ratio`, an `int` written through `proc_dointvec` (negative values included, as Linux).
    pub ratio: i64,
    pub kbytes: u64,
    pub admin_kbytes: u64,
    pub user_kbytes: u64,
}

impl Knobs {
    /// Linux's defaults before `init_user_reserve`/`init_admin_reserve` (util.c:781-786).
    pub const LINUX: Knobs = Knobs { mode: GUESS, ratio: 50, kbytes: 0, admin_kbytes: 1 << 13, user_kbytes: 1 << 17 };

    /// `vm_commit_limit`: kbytes when set, else RAM x ratio / 100 (the int ratio widened as C widens it).
    pub fn commit_limit(&self, ram_pages: u64) -> u64 {
        if self.kbytes != 0 {
            self.kbytes / PAGE_KB
        } else {
            ram_pages.wrapping_mul(self.ratio as u64) / 100
        }
    }

    /// `__vm_enough_memory` after `vm_acct_memory(pages)` made the total `committed`: whether the request may
    /// stay. `total_vm`: the asking address space's pages (None: no `mm`, as Linux's kernel callers); `admin`:
    /// CAP_SYS_ADMIN of the caller.
    pub fn allows(&self, pages: u64, committed: u64, ram_pages: u64, total_vm: Option<u64>, admin: bool) -> bool {
        match self.mode {
            ALWAYS => true,
            GUESS => pages <= ram_pages,
            _ => {
                let mut allowed = self.commit_limit(ram_pages) as i128;
                if !admin {
                    allowed -= (self.admin_kbytes / PAGE_KB) as i128;
                }
                if let Some(vm) = total_vm {
                    allowed -= (vm / 32).min(self.user_kbytes / PAGE_KB) as i128;
                }
                (committed as i128) < allowed
            }
        }
    }
}

/// Whether MAP_NORESERVE makes a mapping VM_NORESERVE in `mode` (mm/mmap.c:563: not under OVERCOMMIT_NEVER).
pub fn honours_noreserve(mode: u64) -> bool {
    mode != NEVER
}

static MODE: AtomicU64 = AtomicU64::new(Knobs::LINUX.mode);
static RATIO: AtomicI64 = AtomicI64::new(Knobs::LINUX.ratio);
static KBYTES: AtomicU64 = AtomicU64::new(Knobs::LINUX.kbytes);
static ADMIN_KB: AtomicU64 = AtomicU64::new(Knobs::LINUX.admin_kbytes);
static USER_KB: AtomicU64 = AtomicU64::new(Knobs::LINUX.user_kbytes);

pub fn knobs() -> Knobs {
    Knobs { mode: mode(), ratio: RATIO.load(Relaxed), kbytes: KBYTES.load(Relaxed), admin_kbytes: ADMIN_KB.load(Relaxed), user_kbytes: USER_KB.load(Relaxed) }
}

/// `vm.overcommit_memory`.
pub fn mode() -> u64 {
    MODE.load(Relaxed)
}

/// `overcommit_policy_handler`: 0..=2 (`proc_dointvec_minmax` with SYSCTL_ZERO..SYSCTL_TWO), else false.
/// BitsOS's `Committed_AS` is one exact counter, so Linux's per-CPU resync on a switch to 2 has nothing to do.
pub fn set_mode(v: u64) -> bool {
    if v > NEVER {
        return false;
    }
    MODE.store(v, Relaxed);
    true
}

pub fn ratio() -> i64 {
    RATIO.load(Relaxed)
}

/// `overcommit_ratio_handler`: the ratio is stored and `overcommit_kbytes` becomes 0.
pub fn set_ratio(v: i64) {
    RATIO.store(v, Relaxed);
    KBYTES.store(0, Relaxed);
}

pub fn kbytes() -> u64 {
    KBYTES.load(Relaxed)
}

/// `overcommit_kbytes_handler`: the size is stored and `overcommit_ratio` becomes 0.
pub fn set_kbytes(v: u64) {
    KBYTES.store(v, Relaxed);
    RATIO.store(0, Relaxed);
}

pub fn admin_reserve_kbytes() -> u64 {
    ADMIN_KB.load(Relaxed)
}

pub fn set_admin_reserve_kbytes(v: u64) {
    ADMIN_KB.store(v, Relaxed);
}

pub fn user_reserve_kbytes() -> u64 {
    USER_KB.load(Relaxed)
}

pub fn set_user_reserve_kbytes(v: u64) {
    USER_KB.store(v, Relaxed);
}

/// The reserves for `free_kbytes` of free memory at boot (mm/mmap.c `init_user_reserve`, `init_admin_reserve`):
/// a 32nd of it, at most 128 MiB and 8 MiB.
pub fn reserves_for(free_kbytes: u64) -> (u64, u64) {
    ((free_kbytes / 32).min(1 << 17), (free_kbytes / 32).min(1 << 13))
}

/// Subsys initcall of Linux: the reserves from the free memory now.
fn init_reserves() -> Result<(), &'static str> {
    let free = mm_core::frames().ok_or("no frame allocator: the reserves keep Linux's defaults")?.stats().free_bytes >> 10;
    let (user, admin) = reserves_for(free);
    set_user_reserve_kbytes(user);
    set_admin_reserve_kbytes(admin);
    Ok(())
}
kreg::initcall!(kreg::Level::Core, "mm.overcommit", init_reserves);

#[cfg(test)]
mod tests {
    use super::*;

    const RAM: u64 = 1 << 20; // 4 GiB in pages

    /// Mode 0 refuses only a single request larger than RAM plus swap; Committed_AS does not matter.
    #[test]
    fn guess_refuses_only_a_request_larger_than_ram() {
        let k = Knobs::LINUX;
        assert!(k.allows(RAM, u64::MAX / 2, RAM, Some(0), false), "Committed_AS does not matter in mode 0");
        assert!(!k.allows(RAM + 1, RAM + 1, RAM, None, true));
    }

    /// Mode 1 grants every request, however large.
    #[test]
    fn always_refuses_nothing() {
        let k = Knobs { mode: ALWAYS, ..Knobs::LINUX };
        assert!(k.allows(u64::MAX, u64::MAX, RAM, None, false));
    }

    /// Mode 2 grants only below CommitLimit, less the admin reserve for a caller without CAP_SYS_ADMIN and the user reserve for a process.
    #[test]
    fn never_compares_committed_with_the_limit_less_the_reserves() {
        let k = Knobs { mode: NEVER, admin_kbytes: 8 << 10, user_kbytes: 128 << 10, ..Knobs::LINUX };
        let limit = RAM / 2;
        assert_eq!(k.commit_limit(RAM), limit);
        assert!(k.allows(1, limit - 1, RAM, None, true));
        assert!(!k.allows(1, limit, RAM, None, true), "strictly below the limit");
        let admin = 8 << 8;
        assert!(!k.allows(1, limit - admin, RAM, None, false) && k.allows(1, limit - admin - 1, RAM, None, false));
        // The user reserve: a 32nd of the space, at most user_reserve_kbytes.
        assert!(!k.allows(1, limit - 10, RAM, Some(320), true) && k.allows(1, limit - 11, RAM, Some(320), true));
        assert!(!k.allows(1, limit - (32 << 8), RAM, Some(u64::MAX / 2), true));
    }

    /// overcommit_kbytes, when set, decides CommitLimit instead of the ratio; a negative ratio wraps as Linux's unsigned C does.
    #[test]
    fn kbytes_wins_over_ratio_and_a_negative_ratio_wraps_as_c() {
        let k = Knobs { mode: NEVER, kbytes: 400, ..Knobs::LINUX };
        assert_eq!(k.commit_limit(RAM), 100);
        let k = Knobs { mode: NEVER, ratio: 200, ..Knobs::LINUX };
        assert_eq!(k.commit_limit(RAM), 2 * RAM);
        let k = Knobs { ratio: -1, ..Knobs::LINUX };
        assert_eq!(k.commit_limit(100), 100u64.wrapping_mul(u64::MAX) / 100);
    }

    /// MAP_NORESERVE counts in modes 0 and 1 only, and the reserves are Linux's min(3% of free memory, 128 MiB / 8 MiB).
    #[test]
    fn noreserve_and_reserves_as_linux() {
        assert!(honours_noreserve(GUESS) && honours_noreserve(ALWAYS) && !honours_noreserve(NEVER));
        assert_eq!(reserves_for(24 << 20), (128 << 10, 8 << 10));
        assert_eq!(reserves_for(64 << 10), (2 << 10, 2 << 10), "3% of a small machine's free memory");
    }
}

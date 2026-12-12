//! The overcommit sysctls of `/proc/sys/vm` (mm/util.c `util_sysctl_table`): `overcommit_memory` (0..=2,
//! `overcommit_policy_handler`), `overcommit_ratio` (`proc_dointvec`; writing it zeroes `overcommit_kbytes`),
//! `overcommit_kbytes` (`proc_doulongvec_minmax`; writing it zeroes the ratio), `user_reserve_kbytes` and
//! `admin_reserve_kbytes`. The values live in `mm::overcommit`, which every commit charge reads; its getters serve
//! the files directly, the setters here add the sysctl's answer.

use alloc::format;
use alloc::vec::Vec;
use uapi::errno::EINVAL;
use vfs::synth::FileSource;
use vfs::sysctl::{non_negative, write_int};
use vfs::{Cred, Errno};

pub(super) fn set_mode(v: i64) -> Result<(), Errno> {
    let v = non_negative(v)?;
    if mm::overcommit::set_mode(v) { Ok(()) } else { Err(EINVAL) }
}

pub(super) fn set_kbytes(v: u64) -> Result<(), Errno> {
    mm::overcommit::set_kbytes(v);
    Ok(())
}

pub(super) fn set_user_reserve(v: u64) -> Result<(), Errno> {
    mm::overcommit::set_user_reserve_kbytes(v);
    Ok(())
}

pub(super) fn set_admin_reserve(v: u64) -> Result<(), Errno> {
    mm::overcommit::set_admin_reserve_kbytes(v);
    Ok(())
}

/// `overcommit_ratio`: an int that may be negative, so it is read back signed (the shared int knob reads unsigned).
pub(super) struct Ratio;

impl FileSource for Ratio {
    fn render(&self, _who: Cred) -> Result<Vec<u8>, Errno> {
        Ok(format!("{}\n", mm::overcommit::ratio()).into_bytes())
    }
    fn write(&self, _who: Cred, data: &[u8]) -> Result<usize, Errno> {
        write_int(data, |v| {
            mm::overcommit::set_ratio(v);
            Ok(())
        })
    }
}

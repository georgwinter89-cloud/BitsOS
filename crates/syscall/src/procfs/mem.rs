//! `/proc/<pid>/mem` (linux-7.3.1/fs/proc/base.c `mem_open` :851, `mem_rw` :880): the process's memory read
//! at the file position as an address. Opening needs ptrace access (EACCES); a read stops at the first page
//! that cannot be read and answers EIO when not one byte came (`access_remote_vm` returned 0); once the
//! memory is gone a read gives 0 bytes. The open binds the memory it saw (`proc_mem_open` keeps the mm in
//! `file->private_data`), as pagemap's does: after the target's execve the descriptor reads and writes nothing,
//! so a handle opened before a set-uid exec never reaches the set-uid image (STB).
//!
//! A write goes through `write_at` (INT-W21, FS-16 CR to AB): the same page-by-page walk, stopping at the first
//! page that cannot be written, EIO when not one byte went in. Linux writes with FOLL_FORCE, so a debugger can
//! poke a private read-only page (a breakpoint into text, copy-on-write); V2's `copy_to_user` keeps the mapping's
//! protection, so such a page answers EIO here (no program of V2's set relies on it).

use super::{Target, may_attach_mm};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use mm::AddressSpace;
use uapi::errno::*;
use vfs::synth::FileSource;
use vfs::{Cred, Errno};

pub(super) struct Mem(pub(super) Target);

/// One open: the memory seen at open.
struct Opened {
    t: Target,
    mm: Weak<AddressSpace>,
}

impl FileSource for Mem {
    /// The open's one check, on the image it binds (`mm_access` checks and grabs in one step; vfs asks `bind` at
    /// every open): an execve sets the new cred before the new image, so the image seen here is judged by its own
    /// cred, never by an older one. pagemap's and the memory-showing pid files' binds check the same way.
    fn bind(&self, _who: Cred) -> Result<Option<Arc<dyn FileSource>>, Errno> {
        let (_, p) = self.0.live()?;
        if !may_attach_mm(&p) {
            return Err(EACCES);
        }
        Ok(Some(Arc::new(Opened { t: self.0.clone(), mm: Arc::downgrade(&p.mm) })))
    }
    fn render(&self, _who: Cred) -> Result<Vec<u8>, Errno> {
        Ok(Vec::new())
    }
    /// Every position is an address: the file has no end of its own.
    fn live_size(&self) -> Option<u64> {
        Some(u64::MAX)
    }
    fn size(&self) -> u64 {
        0
    }
    /// A kernel reader (no open, `vfs::file_of`): the current image.
    fn read_live(&self, _who: Cred, pos: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        let Ok((_, p)) = self.0.live() else { return Ok(0) };
        read(&self.0, &p.mm, pos, buf)
    }
    /// write(2) without a position (the file's own position is passed through `write_at` by vfs).
    fn write(&self, who: Cred, data: &[u8]) -> Result<usize, Errno> {
        self.write_at(who, 0, data)
    }
    fn write_at(&self, _who: Cred, pos: u64, data: &[u8]) -> Result<usize, Errno> {
        let Ok((_, p)) = self.0.live() else { return Ok(0) };
        write(&self.0, &p.mm, pos, data)
    }
}

impl FileSource for Opened {
    fn render(&self, _who: Cred) -> Result<Vec<u8>, Errno> {
        Ok(Vec::new())
    }
    fn live_size(&self) -> Option<u64> {
        Some(u64::MAX)
    }
    fn size(&self) -> u64 {
        0
    }
    fn read_live(&self, _who: Cred, pos: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        // `mmget_not_zero` failing: the image of the open is gone (an execve or the end).
        let Some(mm) = self.mm.upgrade() else { return Ok(0) };
        read(&self.t, &mm, pos, buf)
    }
    fn write(&self, who: Cred, data: &[u8]) -> Result<usize, Errno> {
        self.write_at(who, 0, data)
    }
    fn write_at(&self, _who: Cred, pos: u64, data: &[u8]) -> Result<usize, Errno> {
        let Some(mm) = self.mm.upgrade() else { return Ok(0) };
        write(&self.t, &mm, pos, data)
    }
}

fn finished(t: &Target) -> bool {
    t.group().map_or(true, |g| g.is_finished())
}

fn read(t: &Target, mm: &AddressSpace, pos: u64, buf: &mut [u8]) -> Result<usize, Errno> {
    if finished(t) {
        return Ok(0);
    }
    let mut got = 0;
    while got < buf.len() {
        let a = pos.saturating_add(got as u64);
        let n = ((4096 - (a & 4095)) as usize).min(buf.len() - got);
        if mm.copy_from_user(&mut buf[got..got + n], a).is_err() {
            break;
        }
        got += n;
    }
    if got == 0 && !buf.is_empty() {
        return Err(EIO);
    }
    Ok(got)
}

fn write(t: &Target, mm: &AddressSpace, pos: u64, data: &[u8]) -> Result<usize, Errno> {
    if finished(t) {
        return Ok(0);
    }
    let mut put = 0;
    while put < data.len() {
        let a = pos.saturating_add(put as u64);
        let n = ((4096 - (a & 4095)) as usize).min(data.len() - put);
        if mm.copy_to_user(a, &data[put..put + n]).is_err() {
            break;
        }
        put += n;
    }
    if put == 0 && !data.is_empty() {
        klog::event!(Debug, "proc", "mem.write_fault", tgid = t.tgid, addr = pos);
        return Err(EIO);
    }
    Ok(put)
}

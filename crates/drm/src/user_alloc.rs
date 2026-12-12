//! RV-7 (audit D1): memory whose size a program chooses in an ioctl. Linux bounds it by the allocator each copy
//! goes through: `kmalloc` (`memdup_array_user`, `kmalloc_array`, `kmalloc_objs`) refuses more than
//! `KMALLOC_MAX_SIZE` = 4 MiB, `kvmalloc` (`vmemdup_array_user`) more than INT_MAX, both with ENOMEM. Within the
//! bound the memory is taken without the OOM killer (`no_retry`): a refusal is the caller's ENOMEM, never another
//! program killed for it. A kill of the caller ends a long copy between its pieces, as vmalloc stops for one.

use crate::dispatch::Ctx;
use alloc::vec::Vec;
use linux::errno::*;
use vfs::Errno;

/// `KMALLOC_MAX_SIZE` = 1 << (MAX_PAGE_ORDER + PAGE_SHIFT) (linux-7.3.1/include/linux/slab.h:667,
/// include/linux/mmzone.h:31: MAX_PAGE_ORDER 10, PAGE_SHIFT 12 on x86-64).
pub(crate) const KMALLOC_MAX_SIZE: u64 = 1 << (10 + 12);
/// `kvmalloc` refuses more than `INT_MAX` bytes (linux-7.3.1/mm/slub.c `__kvmalloc_node_noprof`).
pub(crate) const KVMALLOC_MAX: u64 = i32::MAX as u64;
/// User memory is copied in pieces of this size, so a refused range costs no more than the piece before it.
const COPY_PIECE: usize = 1 << 16;

/// The Linux allocator a program-sized copy stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alloc {
    Kmalloc,
    Kvmalloc,
}

impl Alloc {
    fn max(self) -> u64 {
        match self {
            Alloc::Kmalloc => KMALLOC_MAX_SIZE,
            Alloc::Kvmalloc => KVMALLOC_MAX,
        }
    }
}

/// The size check of Linux's `kmalloc_array(n, size)` / `kmalloc_objs` for `n` elements of Linux's `size`:
/// ENOMEM above `KMALLOC_MAX_SIZE`.
pub(crate) fn kmalloc_array(n: u64, size: u64) -> Result<(), Errno> {
    match n.checked_mul(size) {
        Some(b) if b <= KMALLOC_MAX_SIZE => Ok(()),
        _ => Err(ENOMEM),
    }
}

/// Room for `n` more elements a program asked for: ENOMEM when memory is short, never the OOM killer.
pub(crate) fn reserve<T>(v: &mut Vec<T>, n: usize) -> Result<(), Errno> {
    let _frame = mm_core::oom::no_retry();
    v.try_reserve_exact(n).map_err(|_| ENOMEM)
}

/// Between two pieces of a program's memory: only a kill (EINTR) or unplug (ENODEV) ends the copy. A plain signal
/// does not, as Linux's `copy_from_user`, which only a fatal signal cuts short.
pub(crate) fn stop_copy(ctx: &Ctx) -> Option<Errno> {
    if ctx.mem.interrupted() {
        return Some(EINTR);
    }
    ctx.dev.unplugged().then_some(ENODEV)
}

/// `n` bytes from the program at `addr`, allocated as `alloc` (memdup_user / vmemdup_user): ENOMEM above its
/// limit or without memory (before user memory is read, as Linux), EFAULT for an address the program does not
/// have; between pieces a kill or unplug ends it (`stop_copy`).
pub(crate) fn copy_in(ctx: &Ctx, addr: u64, n: u64, alloc: Alloc) -> Result<Vec<u8>, Errno> {
    if n > alloc.max() {
        return Err(ENOMEM);
    }
    let mut v = Vec::new();
    reserve(&mut v, n as usize)?;
    read_pieces(ctx, addr, n as usize, |b| v.extend_from_slice(b))?;
    Ok(v)
}

/// `n` elements of `width` bytes (1, 2, 4, 8, ... up to 256) from the program at `addr`, each decoded as it is
/// read: room for all first (ENOMEM before any user memory is read), then read as `copy_in` reads.
pub(crate) fn read_array<T>(ctx: &Ctx, addr: u64, n: usize, width: usize, decode: impl Fn(&[u8]) -> T) -> Result<Vec<T>, Errno> {
    let mut v = Vec::new();
    reserve(&mut v, n)?;
    let bytes = n.checked_mul(width).ok_or(ENOMEM)?;
    read_pieces(ctx, addr, bytes, |b| v.extend(b.chunks_exact(width).map(&decode)))?;
    Ok(v)
}

/// The program's `n` bytes at `addr` to `sink` in pieces (each a whole number of any element width up to 256),
/// with `stop_copy` before each: EFAULT for an address the program does not have.
fn read_pieces(ctx: &Ctx, addr: u64, n: usize, mut sink: impl FnMut(&[u8])) -> Result<(), Errno> {
    let mut piece = [0u8; 256];
    let mut big = Vec::new();
    let mut done = 0;
    while done < n {
        if let Some(e) = stop_copy(ctx) {
            return Err(e);
        }
        let k = (n - done).min(COPY_PIECE);
        let at = addr.checked_add(done as u64).ok_or(EFAULT)?;
        let buf: &mut [u8] = if k <= piece.len() {
            &mut piece[..k]
        } else {
            if big.is_empty() {
                big.try_reserve_exact(COPY_PIECE).map_err(|_| ENOMEM)?;
                big.resize(COPY_PIECE, 0);
            }
            &mut big[..k]
        };
        if !ctx.mem.read(at, buf) {
            return Err(EFAULT);
        }
        sink(buf);
        done += k;
    }
    Ok(())
}

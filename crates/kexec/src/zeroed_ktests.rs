//! After a Reload the RAM holds what the previous kernel left (its programs' pages, its page cache, secrets):
//! the new kernel must hand none of it to a program. Two ktests of the run `rb/20-reload` (class Run: a plain
//! ktest boot skips them, it came from no Reload), which reload_scenario.py calls around its first Reload:
//!
//! - `rb.reload.fill_free` in the old kernel: a program's address space takes half of the free memory, writes
//!   `PATTERN` with the page's number into every 64-bit word, and ends, so those frames go back to the free
//!   lists dirty.
//! - `rb.reload.zeroed` in the new kernel (red when this boot came from no Reload): an address space maps half
//!   of the free memory anonymously and as a memfd (tmpfs) file, both as a program gets them, and reads every
//!   byte back: anything but zero is a frame handed out unzeroed, named with its physical address and whether it
//!   holds the old kernel's pattern. No behaviour changes unless it is red.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use ktest::{TestResult, kassert, ktest};
use mm::linux::{MAP_ANONYMOUS, MAP_PRIVATE, MAP_SHARED};
use mm::{AddressSpace, Fill};

const P: u64 = 4096;
/// The top half of every word `fill_free` writes ("BitsOS code"); the bottom half is the page's number.
const PATTERN: u64 = 0xB175_C0DE_0000_0000;
const RW: u64 = 3;

fn space() -> Result<AddressSpace, String> {
    AddressSpace::with_fill(Fill::OnFault).map_err(|e| format!("address space: {e:?}"))
}

/// Half of what is free now, in whole 2 MiB pieces (leaves the other half to the running system).
fn half_free() -> Result<u64, String> {
    let free = mm_core::frames().ok_or("no frame allocator")?.stats().free_bytes;
    let len = (free / 2) & !((2 << 20) - 1);
    kassert!(len >= 64 << 20, "only {} MiB free: too little to show anything", free >> 20);
    Ok(len)
}

fn fill_free() -> TestResult {
    let len = half_free()?;
    let a = space()?;
    let m = a.sys_mmap(0, len, RW, MAP_ANONYMOUS | MAP_PRIVATE, 0).map_err(|e| format!("mmap: {e:?}"))?;
    let mut page = vec![0u8; P as usize];
    for i in 0..len / P {
        for (w, c) in page.chunks_exact_mut(8).enumerate() {
            c.copy_from_slice(&(PATTERN | (i << 9) | w as u64).to_le_bytes());
        }
        a.copy_to_user(m + i * P, &page).map_err(|e| format!("write page {i}: {e:?}"))?;
    }
    let resident = a.resident_pages();
    drop(a);
    klog::event!(Info, "kexec", "ktest.fill_free", mib = len >> 20, resident_pages = resident);
    kassert!(resident >= len / P, "only {resident} of {} pages were written", len / P);
    Ok(())
}
ktest!("rb.reload.fill_free", Run("rb/20-reload"), fill_free);

/// Reads `len` bytes at `m` of `a`; the first word that is not zero, with its virtual and physical address.
fn first_dirty(a: &AddressSpace, m: u64, len: u64) -> Result<Option<(u64, u64, u64)>, String> {
    let mut page = vec![0u8; P as usize];
    for i in 0..len / P {
        a.copy_from_user(&mut page, m + i * P).map_err(|e| format!("read page {i}: {e:?}"))?;
        if let Some(w) = page.chunks_exact(8).position(|c| c != [0u8; 8]) {
            let va = m + i * P + w as u64 * 8;
            let word = u64::from_le_bytes(page[w * 8..w * 8 + 8].try_into().map_err(|_| "word")?);
            let phys = hal::paging::translate(a.root(), va & !(P - 1)).map_or(0, |(p, _)| p);
            return Ok(Some((va, phys, word)));
        }
    }
    Ok(None)
}

fn verdict(what: &str, dirty: Option<(u64, u64, u64)>) -> TestResult {
    if let Some((va, phys, word)) = dirty {
        let old = if word & 0xFFFF_FFFF_0000_0000 == PATTERN { "the previous kernel's fill pattern" } else { "other bytes" };
        return ktest::fail(&format!("{what}: a program reads {word:#018x} ({old}) at {va:#x}, physical {phys:#x}: a frame was handed out unzeroed"));
    }
    Ok(())
}

fn zeroed() -> TestResult {
    let counter = crate::boot::facts().map_or(0, |f| f.counter);
    kassert!(counter > 0, "this kernel was started by the firmware, not by a Reload: nothing to check");
    let len = half_free()?;
    let a = space()?;
    let anon = a.sys_mmap(0, len / 2, RW, MAP_ANONYMOUS | MAP_PRIVATE, 0).map_err(|e| format!("mmap: {e:?}"))?;
    verdict("anonymous memory", first_dirty(&a, anon, len / 2)?)?;
    let f = vfs::memfd::create(b"rb-zeroed", 0, vfs::Cred::ROOT).map_err(|e| format!("memfd: {e}"))?;
    f.inode().ok_or("no inode")?.truncate(len / 2).map_err(|e| format!("size: {e}"))?;
    let file = a.sys_mmap_file(0, len / 2, RW, MAP_SHARED, 0, &mut |l| vfs::mmap::check(&f, RW, MAP_SHARED, 0, l)).map_err(|e| format!("mmap memfd: {e}"))?;
    verdict("a memfd's pages (tmpfs)", first_dirty(&a, file, len / 2)?)?;
    klog::event!(Info, "kexec", "ktest.zeroed", reload = counter, mib = len >> 20);
    Ok(())
}
ktest!("rb.reload.zeroed", Run("rb/20-reload"), zeroed);

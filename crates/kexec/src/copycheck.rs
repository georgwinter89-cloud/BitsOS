//! R-4: did the stub copy the new kernel exactly? The old kernel hashes what it staged (read through the list,
//! the bytes the stub copies from) and hands sizes and hashes on in a crash-page driver note
//! (`crash::hand_on_note`, tag "RBCP"); the new kernel hashes the same bytes where the stub put them, once at boot,
//! and says plainly whether they agree. R-5 (Georg 05.12., "Ja, anhalten"): an image that differs halts the start
//! before any disk driver binds ([`start`], `boot::halt_wrong_image`); a wrong initramfs alone is said and the start
//! goes on. Both parts the stub copies are checked: the initramfs whole, and the
//! image's read-only part (`read_only_len`), as Linux's purgatory checks every segment it loaded
//! (`arch/x86/purgatory/purgatory.c` `verify_sha256_digest`). The image's data and bss are not: the new kernel
//! writes them before it can check anything.

use crate::boot::{self, Facts};
use crate::crash::record::le64;
use crate::elf::{Layout, PF_W};
use crate::kimage::PAGE;

/// The driver-note tag of the copy check.
pub const TAG: u32 = u32::from_le_bytes(*b"RBCP");

/// What the old kernel staged of one part. `bytes == 0`: nothing of it to check (the running initramfs was handed
/// on as it is; an image with no read-only part).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub bytes: u64,
    pub fnv: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopyNote {
    pub image: Part,
    pub initrd: Part,
}

impl CopyNote {
    pub fn encode(&self) -> [u8; 32] {
        let mut b = [0u8; 32];
        for (i, w) in [self.image.bytes, self.image.fnv, self.initrd.bytes, self.initrd.fnv].into_iter().enumerate() {
            b[i * 8..i * 8 + 8].copy_from_slice(&w.to_le_bytes());
        }
        b
    }
    /// `None` for anything but 32 bytes (an emptied note: the Reload that wrote it did not happen).
    pub fn parse(b: &[u8]) -> Option<CopyNote> {
        if b.len() != 32 {
            return None;
        }
        let part = |i: usize| Part { bytes: le64(b, i), fnv: le64(b, i + 8) };
        Some(CopyNote { image: part(0), initrd: part(16) })
    }
}

/// The bytes of the image from its start that the new kernel never writes: up to the end of the last segment
/// without PF_W below the first page a PF_W segment touches (the new tables map them read-only, and nothing
/// patches code here). Gaps in between are zero in both kernels. Pure.
pub fn read_only_len(l: &Layout) -> u64 {
    let first_w = l.segs.iter().filter(|s| s.flags & PF_W != 0 && s.memsz > 0).map(|s| s.vaddr & !(PAGE - 1)).min().unwrap_or(u64::MAX);
    l.segs
        .iter()
        .filter(|s| s.flags & PF_W == 0 && s.vaddr.saturating_add(s.memsz) <= first_w)
        .map(|s| s.vaddr + s.memsz)
        .max()
        .map_or(0, |end| end.saturating_sub(l.lo))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The bytes the new kernel got are the ones staged.
    Same { bytes: u64, fnv: u64 },
    /// Nothing of this part to check.
    NotCopied,
    /// Size or hash differ: the copy in the jump went wrong.
    Differs { want_bytes: u64, want_fnv: u64, got_bytes: u64, got_fnv: u64 },
    /// The bytes could not be read here (no heap for the hash, or released already).
    Unreadable,
}

impl Verdict {
    /// One line for the halt's record (R-8): the part and what the check found.
    pub fn text(&self, what: &str) -> alloc::string::String {
        match *self {
            Verdict::Same { bytes, fnv } => alloc::format!("{what}: copied exactly ({bytes} bytes, fnv {fnv:#018x})"),
            Verdict::NotCopied => alloc::format!("{what}: nothing of it was copied"),
            Verdict::Unreadable => alloc::format!("{what}: could not be hashed here, not checked"),
            Verdict::Differs { want_bytes, want_fnv, got_bytes, got_fnv } => alloc::format!(
                "{what}: differs, staged {want_bytes} bytes fnv {want_fnv:#018x}, got {got_bytes} bytes fnv {got_fnv:#018x}"
            ),
        }
    }
}

/// Compares what the old kernel staged with what this kernel got (`got_fnv`: the hash of `got_bytes` where the
/// stub put them, `None` when they could not be read).
pub fn judge(want: &Part, got_bytes: u64, got_fnv: Option<u64>) -> Verdict {
    if want.bytes == 0 {
        return Verdict::NotCopied;
    }
    match got_fnv {
        None => Verdict::Unreadable,
        Some(f) if f == want.fnv && got_bytes == want.bytes => Verdict::Same { bytes: got_bytes, fnv: f },
        Some(f) => Verdict::Differs { want_bytes: want.bytes, want_fnv: want.fnv, got_bytes, got_fnv: f },
    }
}

/// The new kernel's look at one part (`region`: where it lies here and how long, `None` when it cannot be
/// read): its hash, taken when `always` (the plain kernels log the initramfs's) or when the note asks for the
/// check, and the verdict when there is a note.
pub fn hash_and_judge(want: Option<&Part>, region: Option<(u64, u64)>, always: bool) -> (Option<u64>, Option<Verdict>) {
    let wanted = always || want.is_some_and(|w| w.bytes != 0);
    let hash = region.filter(|_| wanted).and_then(|(p, n)| boot::fnv_phys(p, n));
    let got_bytes = region.map_or(0, |r| r.1);
    (hash, want.map(|w| judge(w, got_bytes, hash)))
}

/// R-5: whether the start goes on after the copy check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Go,
    /// This kernel's own code or read-only data is not what the kernel before staged.
    Halt,
}

/// R-5: only an image that differs halts. The initramfs is data this kernel only unpacks, so a wrong one is said
/// (`reload.copy_differs what=initrd`) and the start goes on; an image that could not be hashed is not known to be
/// wrong (R-5 names only a difference), it is said as unchecked and the start goes on. Pure.
pub fn start(f: &Facts) -> Start {
    match f.copy_image {
        Some(Verdict::Differs { .. }) => Start::Halt,
        Some(Verdict::Same { .. } | Verdict::NotCopied | Verdict::Unreadable) | None => Start::Go,
    }
}

//! What this kernel was started with: the BootInfo the kernel hands over (`set_boot_info`), its CONFIG keys for
//! kexec, and the hand-over facts the `handover` event and `reload_info` report (counter, TSC, initramfs hash).

use crate::Fnv;
use alloc::string::{String, ToString};
use bootinfo::{BootInfo, module_kind};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use ksync::Once;
use zeroize::Zeroize;

static BOOT: Once<(BootInfo<'static>, u64)> = Once::new();
/// The kernel's own page-table root, taken when the kernel hands its BootInfo over (before any program ran and
/// left its own root in CR3).
static KERNEL_ROOT: Once<u64> = Once::new();
static FACTS: Once<Facts> = Once::new();

/// RB-18: secret values [`blank_config`] blanked in the CONFIG record.
static BLANKED: AtomicU32 = AtomicU32::new(0);
static BLANK_DONE: AtomicBool = AtomicBool::new(false);
/// RB-18: what the running kernel still holds in clear (`config::get`), for a Reload whose stick does not answer.
static LIVE_SECRETS: Once<fn(&str) -> Option<String>> = Once::new();

/// GP-GUARD: lines the kernel's config module put over the record (the Gaming-PC profile's never-relaxed lines, or
/// the whole fallback when the loader named no profile). Empty on every other machine.
static IMPOSED: Once<alloc::vec::Vec<(&'static str, &'static str)>> = Once::new();

/// The kernel's config module calls this once, before any reader of [`config`]: these lines win over the record's,
/// and an empty value takes the key away. The block layer, the window rule and the panic mode read CONFIG through
/// [`config`], so without this they would still see what the kernel's own map no longer says.
pub fn set_imposed(lines: alloc::vec::Vec<(&'static str, &'static str)>) {
    IMPOSED.get_or_init(|| lines);
}

/// `Some(value)` when the kernel imposed `key` (pure; an empty value means "no such line").
pub fn imposed_value<'a>(lines: &'a [(&'static str, &'static str)], key: &str) -> Option<&'a str> {
    lines.iter().rev().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// The kernel's config module calls this before `set_boot_info`.
pub fn set_live_secrets(f: fn(&str) -> Option<String>) {
    LIVE_SECRETS.get_or_init(|| f);
}

/// See [`set_live_secrets`] (`None`: nothing is kept).
pub(crate) fn live_secret(key: &str) -> Option<String> {
    LIVE_SECRETS.get().and_then(|f| f(key))
}

/// RB-18: spaces over every secret value in the `len` bytes of CONFIG text at physical `phys`; how many were blanked
/// (a value a former kernel blanked already does not count). The text is read into a private copy, so no reference
/// into the bytes this writes is alive across the write.
pub(crate) fn blank_record(phys: u64, len: usize) -> u32 {
    let mut text = alloc::vec![0u8; len];
    if !hal::kexec_stub::read_phys(phys, &mut text) {
        klog::event!(Warn, "kexec", "config.blank_failed", phys = klog::Hex(phys), bytes = len; "the CONFIG record could not be read: nothing blanked");
        return 0;
    }
    let mut n = 0;
    for r in crate::secret::value_ranges(&text) {
        if text[r.clone()].iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if hal::kexec_stub::fill_keep(phys + r.start as u64, r.len() as u64, b' ') {
            n += 1;
        } else {
            klog::event!(Warn, "kexec", "config.blank_failed", phys = klog::Hex(phys + r.start as u64), bytes = r.len(); "a secret value could not be blanked");
        }
    }
    text.zeroize();
    n
}

/// RB-18: blanks the secret values in this kernel's CONFIG record, once: the kernel calls it right after
/// `config::init` took them, then parses its BootInfo again (nothing may read the block through a slice made before
/// this write), and `set_boot_info` calls it for a kernel that did not. Refused, logged, when the RAM at `phys` does
/// not hold the record `bi` reads: `phys` is the caller's word, and this writes there.
pub fn blank_config(bi: &BootInfo<'_>, phys: u64) -> u32 {
    if BLANK_DONE.load(Ordering::Acquire) {
        return BLANKED.load(Ordering::Acquire);
    }
    let (Some(off), Some(text)) = (bi.config_offset(), bi.config()) else { return 0 };
    let at = phys + off as u64;
    let len = text.len();
    let mut now = alloc::vec![0u8; len];
    let same = hal::kexec_stub::read_phys(at, &mut now) && now == text;
    now.zeroize();
    if !same {
        klog::event!(Warn, "kexec", "config.blank_refused", phys = klog::Hex(phys); "this is not the BootInfo's address: nothing blanked");
        return 0;
    }
    BLANK_DONE.store(true, Ordering::Release);
    let n = blank_record(at, len);
    BLANKED.store(n, Ordering::Release);
    n
}

/// RB-18: how many secret values this kernel found in its CONFIG record and blanked (`reload_info`, `handover`).
pub fn secrets_blanked() -> u32 {
    BLANKED.load(Ordering::Acquire)
}

/// RB-18: whether the CONFIG record, read from RAM as it is now, holds a secret value (`None`: no BootInfo, or the
/// RAM could not be read: no answer).
pub fn record_holds_secret() -> Option<bool> {
    let (bi, phys) = boot_info()?;
    let (Some(off), Some(text)) = (bi.config_offset(), bi.config()) else { return Some(false) };
    let mut now = alloc::vec![0u8; text.len()];
    if !hal::kexec_stub::read_phys(phys + off as u64, &mut now) {
        return None;
    }
    let holds = crate::secret::holds_value(&now);
    now.zeroize();
    Some(holds)
}

/// The kernel calls this once, before the init calls and right after `config::init` took the CONFIG values, with
/// its BootInfo and the physical address it got in rsi. Later calls change nothing. RB-18: from the first call on
/// the secret values in the CONFIG record are blanks ([`blank_config`]); nothing can read them there.
pub fn set_boot_info(bi: BootInfo<'static>, phys: u64) {
    KERNEL_ROOT.get_or_init(hal::paging::current_root);
    let first = BOOT.get_or_init(|| {
        blank_config(&bi, phys);
        (bi, phys)
    });
    if first.1 != phys {
        klog::event!(Warn, "kexec", "boot_info.again"; "BootInfo was set already; kept");
    }
}

/// INT-A1 (CONTRACTS 6a: the initramfs module is released once FS copied it into tmpfs): set by the kernel
/// after `release_module`. From then on the running initramfs's bytes are gone, so a Reload must bring its own
/// (`stage` refuses "keep the running one").
static INITRD_RELEASED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The kernel calls this right *before* it gives the initramfs module's frames back to the allocator (so no
/// reader sees the flag clear while the frames are already free). It stays set if the release then fails: the
/// conservative side (a Reload must bring an initrd URL, the module is no longer read).
pub fn note_initrd_released() {
    INITRD_RELEASED.store(true, Ordering::Release);
}

/// Whether this kernel released its initramfs module (see `note_initrd_released`).
pub fn initrd_released() -> bool {
    INITRD_RELEASED.load(Ordering::Acquire)
}

/// Whether a BootInfo module's bytes may still be read through `hal::kexec_stub::read_phys` (its module rule):
/// every module except the initramfs once it was released to the frame allocator.
pub fn module_readable(m: &bootinfo::Module<'_>) -> bool {
    m.kind != module_kind::INITRAMFS || !initrd_released()
}

pub fn boot_info() -> Option<(BootInfo<'static>, u64)> {
    BOOT.get().copied()
}

/// The monitor's EDID as bitsboot read it from the firmware (BootInfo tag 21, carried on by every Reload);
/// `None` without one. For GX-4's mode list and SN-5's sink.
pub fn edid() -> Option<&'static [u8]> {
    boot_info().and_then(|(bi, _)| bi.edid())
}

/// The kernel's own root (see `KERNEL_ROOT`); `None` before `set_boot_info`.
pub fn kernel_root() -> Option<u64> {
    KERNEL_ROOT.get().copied()
}

/// A CONFIG.TXT value from the BootInfo (the kernel's rules: `name=value`, `#` comment, last line wins). RB-18: a
/// secret's name is refused (`config::take_secret` and `config::get` are its only ways out): always `None`, logged.
pub fn config(key: &str) -> Option<String> {
    if crate::secret::is_secret(key) {
        klog::event!(Warn, "kexec", "config.secret_refused", key = key; "kexec::boot::config does not hand out a secret");
        return None;
    }
    if let Some(v) = IMPOSED.get().and_then(|l| imposed_value(l, key)) {
        return (!v.is_empty()).then(|| v.to_string());
    }
    let (bi, _) = boot_info()?;
    let text = core::str::from_utf8(bi.config()?).ok()?;
    let mut v = None;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some((k, val)) = line.split_once('=')
            && k.trim() == key
        {
            v = Some(val.trim().to_string());
        }
    }
    v
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub counter: u32,
    pub tsc_hz_handed: u64,
    pub tsc_calibrated_at_reload: u32,
    pub initrd_phys: u64,
    pub initrd_bytes: u64,
    pub initrd_fnv: u64,
    pub config_bytes: u64,
    pub bootinfo_bytes: u64,
    pub secrets_blanked: u32,
    /// R-4: the checks of the copied image (its read-only part) and initramfs against the hashes the kernel
    /// before staged (`None`: it handed on none, as at a firmware start).
    pub copy_image: Option<crate::copycheck::Verdict>,
    pub copy_initrd: Option<crate::copycheck::Verdict>,
}

/// FNV-1a 64 of a physical range, read in pieces (smaller ones when memory is short; `None` without any, or for
/// a range hal refuses).
pub fn fnv_phys(phys: u64, len: u64) -> Option<u64> {
    let mut h = Fnv::new();
    let mut buf = alloc::vec::Vec::new();
    for size in [64 * 1024, 4096, 256] {
        if buf.try_reserve_exact(size).is_ok() {
            buf.resize(size, 0u8);
            break;
        }
    }
    if buf.is_empty() {
        return None;
    }
    let mut off = 0;
    while off < len {
        let n = (len - off).min(buf.len() as u64) as usize;
        if !hal::kexec_stub::read_phys(phys + off, &mut buf[..n]) {
            return None;
        }
        h.update(&buf[..n]);
        off += n as u64;
    }
    Some(h.finish())
}

fn collect() -> Option<Facts> {
    let (bi, _) = boot_info()?;
    let tsc = bi.tsc().unwrap_or_default();
    let initrd = bi.modules().find(|m| m.kind == module_kind::INITRAMFS);
    // The hash only while the module is readable (`module_readable`; collect runs in an initcall, before the
    // release, so in practice always).
    let readable = initrd.filter(module_readable);
    let note = crate::crash::note_from_last(crate::copycheck::TAG).and_then(|b| crate::copycheck::CopyNote::parse(&b));
    // The lean stick kernel skips hashing the initramfs at every boot for one log line (desk 24.10.), but not
    // when the kernel before asks for the copy check (only after a Reload).
    let (hash, copy_initrd) =
        crate::copycheck::hash_and_judge(note.as_ref().map(|n| &n.initrd), readable.map(|m| (m.phys, m.size)), !cfg!(bitsos_no_ktests));
    // The image's read-only part, as long as the kernel before staged it, at most this image's size.
    let image = note.as_ref().map(|n| n.image);
    let image_region = bi.kernel_image().zip(image).map(|(k, w)| (k.phys_base, w.bytes.min(k.phys_size)));
    let (_, copy_image) = crate::copycheck::hash_and_judge(image.as_ref(), image_region, false);
    Some(Facts {
        counter: bi.reload().map(|r| r.counter).unwrap_or(0),
        tsc_hz_handed: tsc.calibrated_hz,
        tsc_calibrated_at_reload: tsc.calibrated_at_reload,
        initrd_phys: initrd.map(|m| m.phys).unwrap_or(0),
        initrd_bytes: initrd.map(|m| m.size).unwrap_or(0),
        initrd_fnv: hash.unwrap_or(0),
        config_bytes: bi.config().map(|c| c.len() as u64).unwrap_or(0),
        bootinfo_bytes: bi.total_size() as u64,
        secrets_blanked: secrets_blanked(),
        copy_image,
        copy_initrd,
    })
}

pub fn facts() -> Option<Facts> {
    FACTS.get().copied()
}

/// Init call: one event with what this kernel was handed (B6), so a Reload round reads the counter, the TSC
/// rate and the initramfs hash from the log.
fn handover_event() -> Result<(), &'static str> {
    let Some(f) = collect() else {
        klog::event!(Warn, "kexec", "boot_info.missing"; "the kernel did not call kexec::set_boot_info; reload refuses until it does");
        return Ok(());
    };
    let f = *FACTS.get_or_init(|| f);
    klog::event!(
        Info,
        "kexec",
        "handover",
        reload = f.counter,
        tsc_hz = f.tsc_hz_handed,
        tsc_from_reload = f.counter > 0 && f.tsc_hz_handed != 0,
        initrd_bytes = f.initrd_bytes,
        initrd_fnv = klog::Hex(f.initrd_fnv),
        config_bytes = f.config_bytes,
        bootinfo_bytes = f.bootinfo_bytes,
        secrets_blanked = f.secrets_blanked
    );
    copy_event(&f);
    if crate::copycheck::start(&f) == crate::copycheck::Start::Halt {
        halt_wrong_image(&f);
    }
    Ok(())
}

/// R-5 (Georg 05.12.): this kernel's own code is known to be wrong, so it stops before the device level. It runs
/// inside `kexec.handover`, a Subsys initcall: no initcall has the Device level, the Service ones (`ext4.data`
/// mounts /data, `fat.stick`, `crash.disk`) come after Subsys, and the kernel binds the PCI drivers (the NVMe and
/// xHCI disks, the Samsung guard's) only after every level (ktest `rb.reload.halt_order`, host test
/// `the_kernel_binds_its_drivers_after_the_init_levels`). R-7: it ends like every stop, by `panic=` and
/// `panic_delay=` (`crash::action`). R-6: the watchdog chip that ran through the jump is served since
/// `fch-wdt.early` (Subsys, before this initcall: ktest `rb.wdt.early_order`) and counts on the stop's grace from
/// here, so it restarts the machine also when this code does not. R-8: the record in the crash page
/// (`crash::halt::Record`). Interrupts go off before the other CPUs stop, as on the panic path: an interrupt after
/// the NMIs could enter the scheduler and wait for a lock or a TLB answer from a stopped CPU, and the reset would
/// never come.
fn halt_wrong_image(f: &Facts) -> ! {
    use crate::crash::{self, halt};
    let reload = f.counter;
    let action = crash::action();
    // The record's lines allocate: built before the other CPUs stop (a stopped CPU may hold the heap's lock).
    let mut rec = halt::Record::open();
    for l in halt::lines(reload, &[("image", f.copy_image), ("initrd", f.copy_initrd)]) {
        rec.line(&l);
    }
    let watchdog = rec.watchdog(action);
    // The journal stays English like every log line; the text console speaks German like its other lines.
    let (then, dann) = halt::then(action, watchdog);
    klog::event!(Error, "kexec", "reload.halted", reload = reload;
        "this kernel's own code is not what the kernel before staged. No disk is bound, /data is not mounted; {then}.");
    // klogd draws the console's log lines; drawn first, `reload.copy_differs` and `reload.halted` stand above.
    klog::drain_deferred(usize::MAX);
    // The boot picture would hide the text console; the sentence goes there in clear, whatever `console_log=`
    // says. No newline after it: it stays the open line, so a log line klogd draws late still lands above it.
    console::bootscreen::fallback("reload.halted", &alloc::format!(
        "\nReload {reload}: Der neue Kernel ist nicht so angekommen, wie der alte ihn bereitgelegt hat. Keine Platte eingebunden, /data nicht eingehängt; {dann}."));
    klog::drain_deferred(usize::MAX);
    hal::cpu::disable_interrupts();
    // Nothing else of this code runs meanwhile; after the drain, since a stopped CPU may hold the log's locks.
    crash::stop_others();
    rec.commit();
    crash::finish(action)
}

/// R-4: whether the stub copied the image and the initramfs exactly, one line each (after a Reload only).
fn copy_event(f: &Facts) {
    if f.copy_image.is_none() && f.copy_initrd.is_none() {
        if f.counter > 0 {
            klog::event!(Warn, "kexec", "reload.copy_unchecked", reload = f.counter;
                "the kernel before handed on no hashes of what it staged (no crash page, or an older kernel): the copy is not checked");
        }
        return;
    }
    copy_line(f.counter, "image", f.copy_image);
    copy_line(f.counter, "initrd", f.copy_initrd);
}

fn copy_line(reload: u32, what: &'static str, v: Option<crate::copycheck::Verdict>) {
    use crate::copycheck::Verdict;
    match v {
        None => {}
        Some(Verdict::NotCopied) => klog::event!(Info, "kexec", "reload.copy_checked", reload = reload, what = what, kept = true; "nothing of it was copied"),
        Some(Verdict::Same { bytes, fnv }) => klog::event!(Info, "kexec", "reload.copy_checked", reload = reload, what = what, bytes = bytes, fnv = klog::Hex(fnv);
            "the stub copied exactly the bytes staged"),
        Some(Verdict::Unreadable) => klog::event!(Warn, "kexec", "reload.copy_unchecked", reload = reload, what = what; "it could not be hashed here: the copy is not checked"),
        Some(Verdict::Differs { want_bytes, want_fnv, got_bytes, got_fnv }) => klog::event!(Error, "kexec", "reload.copy_differs", reload = reload, what = what,
            want_bytes = want_bytes, want_fnv = klog::Hex(want_fnv), got_bytes = got_bytes, got_fnv = klog::Hex(got_fnv);
            "what this kernel got is not what the kernel before staged: the copy in the jump went wrong"),
    }
}
kreg::initcall!(kreg::Level::Subsys, "kexec.handover", handover_event);

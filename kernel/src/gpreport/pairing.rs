//! Wave 65: whether a desk is paired with the MCP service and its key's fingerprint, read from the boot volume
//! where bitsmcp keeps them (`user/services/bitsmcp/src/keys.rs`: `DIR`, `paired\*.der`, `server.crt`), only in a
//! boot whose page shows the row (`super::pairing_shown`: the gate for the service armed, `mcp=service`, and the
//! network tier on). A thread of its own reads them, at the report's start and again whenever a
//! collection or an MCP read of the report asks: the boot volume can be busy for a minute or more (a slow stick
//! making its data volume; a read then waits behind its writes and holds up the stick's other users), so the reader
//! never reads while the data volume is being made, and neither the page's collection nor MCP waits for it. Rows
//! show what it holds (`gp_report::pairing::merge`: a part a read did not know never replaces a known one, and each
//! such read is reported and counted); a pairing made after the page shows in MCP's text within moments. Each read is an event
//! (`gp.report.pairing_read`), which the round's rehearsal holds to that order.
//!
//! What each read says is decided in `gp_report::pairing` (host-tested); this file only reads. The desks are
//! counted by bitsmcp's rule (`mcp_wire::der::shaped_clients`); where bitsmcp asks webpki whether a file is a
//! certificate, the kernel checks its shape, so only a file shaped like one that webpki refuses would count here and
//! not there. The kernel also skips a file past `der::CERT_MAX`, which bitsmcp's `open_with` would still read: the
//! kernel's read on a slow stick stays bounded, and pairing never writes such a file (`client_usable` refuses it),
//! so only one put there by hand counts there and not here.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use fs_ext4::data::{Phase, wait_done};
use gp_report::pairing::{KeyStep, ReadError, is_candidate, key_step, merge, paired};
use gp_report::rows::{self, Pairing, ServerKey};
use ksync::{SpinLock, WaitQueue};
use mcp::der;

/// bitsmcp's `keys::DIR`.
const DIR: &str = "/boot/BITSOS2/mcp";
/// A certificate that is not whole is read again after this, while it still grows (bitsmcp writing it).
const GROW_MS: u64 = 1000;

/// What the reader holds: each read merged in (`merge`), the one state of every pairing row.
static KNOWN: SpinLock<(Pairing, ServerKey)> = SpinLock::named("gp.report.pairing", (Pairing::Reading, ServerKey::Reading));
/// A fresh read is wanted.
static ASKED: AtomicBool = AtomicBool::new(false);
/// Reads done so far (the page's follow-up after a question tells a fresh read by it).
static READS: AtomicU64 = AtomicU64::new(0);
/// Reads that knew less than the reader held, so a known part was kept.
static KEPT: AtomicU64 = AtomicU64::new(0);
static READER: WaitQueue = WaitQueue::new();

/// Starts the reader (under the profile, from `gpreport::start`) and asks for the first read, when the page shows
/// the pairing's row (`super::pairing_shown`). Otherwise nothing is read from the boot volume for it, and the
/// page's MCP row says why remote access is off.
pub(super) fn start() {
    if !super::pairing_shown() {
        klog::event!(Info, "kernel", "gp.report.no_pairing_row", service = super::mcp_started(), net = super::collect::net_on();
            "no remote access this boot (no MCP service, or no network tier): no pairing row");
        return;
    }
    ask();
    if let Err(e) = sched::spawn("gp.report.pairing", sched::Class::Normal, reader) {
        klog::event!(Error, "kernel", "gp.report.pairing_not_started", error = format!("{e:?}"); "the pairing row stays unknown this boot");
    }
}

/// The pairing's row the reader holds; asks for a fresh read.
pub(super) fn row() -> String {
    ask();
    last()
}

/// The pairing's row the reader holds.
pub(super) fn last() -> String {
    let (p, key) = KNOWN.lock().clone();
    rows::pairing(&p, &key)
}

/// How many reads are done.
pub(super) fn reads() -> u64 {
    READS.load(Ordering::Acquire)
}

/// Renews the pairing's row of `r`, when it has one (only a report whose MCP started holds it).
pub(super) fn renew(r: &mut gp_report::Report) {
    if r.rows.iter().any(|x| x.text.starts_with(rows::PAIRING_ROW)) {
        r.renew(rows::PAIRING_ROW, &row());
    }
}

pub(super) fn ask() {
    ASKED.store(true, Ordering::Release);
    READER.wake_one();
}

fn reader() {
    loop {
        READER.wait_until(|| ASKED.swap(false, Ordering::AcqRel));
        while matches!(wait_done(60_000), Phase::Waiting | Phase::Creating) {}
        let (cert, key) = server_key();
        let p = state(cert.as_deref());
        let desks = if let Pairing::Paired(n) = p { n } else { 0 };
        klog::event!(Info, "kernel", "gp.report.pairing_read", pairing = pairing_word(&p), desks = desks, key = key_word(&key));
        let kept = merge(&mut KNOWN.lock(), (p, key));
        if kept {
            let n = KEPT.fetch_add(1, Ordering::AcqRel) + 1;
            klog::event!(Warn, "kernel", "gp.report.pairing_kept", reads = n; "a read knew less than the one before: the row keeps what was read");
        }
        READS.fetch_add(1, Ordering::AcqRel);
    }
}

/// A read error in the words the row shows; only a missing file is `Missing`.
fn read_error(e: vfs::Errno) -> ReadError {
    if e == uapi::errno::ENOENT { ReadError::Missing } else { ReadError::Failed(format!("Lesefehler {e}")) }
}

/// The paired desks; `server`: bitsmcp's own certificate, which never counts as a desk.
fn state(server: Option<&[u8]>) -> Pairing {
    let Some(vol) = fs_fat::stick::volume() else { return Pairing::NoVolume };
    let dir = format!("{DIR}/paired");
    let listing = vfs::root_ns().list_dir(&dir).map_err(read_error).map(|list| {
        list.into_iter()
            .filter(|(n, a)| is_candidate(n, a.size))
            .map(|(n, _)| {
                let path = format!("{dir}/{}", String::from_utf8_lossy(&n));
                vfs::root_ns().read_file(&path, der::CERT_MAX).map_err(|e| format!("Lesefehler {e}"))
            })
            .collect()
    });
    paired(listing, server, vol.writable())
}

/// bitsmcp's certificate and its fingerprint, as its start line and `pair.mjs --expect` write it. A file that is
/// no whole certificate is read again while it changes (bitsmcp's first start may be writing it).
fn server_key() -> (Option<Vec<u8>>, ServerKey) {
    let path = format!("{DIR}/server.crt");
    let mut last: Option<Vec<u8>> = None;
    loop {
        let read = vfs::root_ns().read_file(&path, der::CERT_MAX).map_err(read_error);
        let hash = |d: &[u8]| {
            let mut h = mcp::sha256::Sha256::new();
            h.update(d);
            mcp::sha256::hex(&h.finish())
        };
        match key_step(read.as_deref().map_err(Clone::clone), last.as_deref(), &hash) {
            KeyStep::Again => {
                last = read.ok();
                sched::sleep_ms(GROW_MS);
            }
            KeyStep::Done(k) => {
                if let ServerKey::Unread(why) = &k {
                    klog::event!(Warn, "kernel", "gp.report.key_unread", path = path.as_str(), error = why.as_str());
                }
                let cert = if matches!(k, ServerKey::Made(_)) { read.ok() } else { None };
                return (cert, k);
            }
        }
    }
}

fn pairing_word(p: &Pairing) -> &'static str {
    match p {
        Pairing::Paired(_) => "paired",
        Pairing::NotYet { writable: true } => "not_yet",
        Pairing::NotYet { writable: false } => "not_yet_read_only",
        Pairing::NoVolume => "no_volume",
        Pairing::Reading => "reading",
        Pairing::Unread(_) => "unread",
    }
}

fn key_word(k: &ServerKey) -> &'static str {
    match k {
        ServerKey::Made(_) => "made",
        ServerKey::NotMade => "not_made",
        ServerKey::Incomplete => "incomplete",
        ServerKey::Unread(_) => "unread",
        ServerKey::Reading => "reading",
    }
}

//! What the pairing reader's reads of the boot volume say (wave 65): the kernel (`kernel/src/gpreport/pairing.rs`)
//! reads bitsmcp's files, this decides what each read, missing file and read error becomes, so every outcome is
//! host-tested: a read error is never shown as "not made", and a certificate still being written is never a key.

use crate::rows::{Pairing, ServerKey};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use mcp_wire::der;

/// A read of the boot volume that failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadError {
    /// The file or folder is not there.
    Missing,
    /// Any other error, in the kernel's words.
    Failed(String),
}

/// What one read of bitsmcp's `server.crt` tells the reader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyStep {
    /// The key's state; `Made` only for a whole certificate.
    Done(ServerKey),
    /// No whole certificate, and not the bytes of the read before: bitsmcp may still be writing it (its first
    /// start), so the reader reads again a moment later. The same bytes twice end as `Incomplete`.
    Again,
}

/// `read`: this read of `server.crt`; `last`: the bytes the read before found (None at the first); `hash`: the
/// SHA-256 in hex, as bitsmcp's start line and `pair.mjs --expect` write it.
pub fn key_step(read: Result<&[u8], ReadError>, last: Option<&[u8]>, hash: &dyn Fn(&[u8]) -> String) -> KeyStep {
    match read {
        Ok(d) if der::certificate(d).is_some() => KeyStep::Done(ServerKey::Made(hash(d))),
        Ok(d) if last != Some(d) => KeyStep::Again,
        Ok(_) => KeyStep::Done(ServerKey::Incomplete),
        Err(ReadError::Missing) => KeyStep::Done(ServerKey::NotMade),
        Err(ReadError::Failed(why)) => KeyStep::Done(ServerKey::Unread(why)),
    }
}

/// Whether the file `name` of `size` bytes in `paired/` is read: only `.der` files. bitsmcp keeps an empty
/// `first.der` open for the one-time pairing; a file past `der::CERT_MAX` is skipped so the read on a slow stick
/// stays bounded (pairing never writes one: bitsmcp's `client_usable` refuses it, see the head of the kernel file).
pub fn is_candidate(name: &[u8], size: u64) -> bool {
    size > 0 && size <= der::CERT_MAX as u64 && name.to_ascii_lowercase().ends_with(b".der")
}

/// The pairing from bitsmcp's `paired/` folder. `dir`: the folder's listing, as the reads of its candidate files
/// (each Ok, or the kernel's words for its read error); `server`: bitsmcp's own certificate, never a desk;
/// `writable`: the boot volume takes the one-time pairing.
pub fn paired(dir: Result<Vec<Result<Vec<u8>, String>>, ReadError>, server: Option<&[u8]>, writable: bool) -> Pairing {
    let files = match dir {
        Ok(f) => f,
        // No folder yet: bitsmcp has not started on this volume, or could not write it.
        Err(ReadError::Missing) => return Pairing::NotYet { writable },
        Err(ReadError::Failed(why)) => return Pairing::Unread(why),
    };
    let mut read = Vec::new();
    for f in files {
        match f {
            Ok(d) => read.push(d),
            // As for bitsmcp: a file that cannot be read may be a pairing.
            Err(why) => return Pairing::Unread(why),
        }
    }
    match der::shaped_clients(read, server.unwrap_or(&[])) {
        0 => Pairing::NotYet { writable },
        n => Pairing::Paired(n),
    }
}

/// W65-4: how many fresh reads in a row may say nothing new before the report page, back after a console
/// question, stops looking for a new pairing. bitsmcp writes a desk's key only after the answer, which comes after
/// the question gave the page back; a question that changed nothing (refused, given up, not a pairing) ends here.
pub const FOLLOW_QUIET: u32 = 5;

/// Whether a read knew the paired folder; a read error, or a boot volume not ready or not answering, did not.
fn pairing_known(p: &Pairing) -> bool {
    matches!(p, Pairing::Paired(_) | Pairing::NotYet { .. })
}

/// Whether a read knew the service's key; a read error, or no read yet, did not.
fn key_known(k: &ServerKey) -> bool {
    matches!(k, ServerKey::Made(_) | ServerKey::NotMade | ServerKey::Incomplete)
}

/// W65-4: what the pairing's reader holds after a fresh read, the one state every row is made from (the page's
/// collections, its follow-up, MCP's text, the file). Each part the read knew replaces the held part; a part it
/// did not know (a read error, a boot volume not ready or not answering) replaces only a part not known either.
/// So a stick whose reads fail now and then never turns a known "ja" or a known key into "unbekannt", and the
/// parts count on their own: a pairing read beside a key that failed is still shown. True when the read knew
/// less than the reader holds and a part was kept: the caller reports and counts it.
pub fn merge(held: &mut (Pairing, ServerKey), read: (Pairing, ServerKey)) -> bool {
    let (p, k) = read;
    let mut kept = false;
    if pairing_known(&p) || !pairing_known(&held.0) {
        held.0 = p;
    } else {
        kept = true;
    }
    if key_known(&k) || !key_known(&held.1) {
        held.1 = k;
    } else {
        kept = true;
    }
    kept
}

/// The page's follow-up after a question: the pairing rows it has held and the reads since it last showed a new
/// row.
#[derive(Clone, Debug)]
pub struct Follow {
    seen: Vec<String>,
    quiet: u32,
}

/// What one fresh read means for the follow-up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowStep {
    /// A new row: the page shows it, and the follow-up reads on.
    Show,
    /// Nothing new yet: read again.
    Again,
    /// [`FOLLOW_QUIET`] reads said nothing new: the follow-up ends.
    Done,
}

impl Follow {
    /// `row`: the pairing row the page holds as it comes back.
    pub fn new(row: String) -> Follow {
        Follow { seen: vec![row], quiet: 0 }
    }

    /// One fresh read's row, made from the reader's held state ([`merge`]). Only a row this follow-up has not held
    /// is news: rows that still come and go (two different read errors before anything was known) would otherwise
    /// rewrite the report file for the rest of the boot. So the follow-up shows at most each row once and ends
    /// after [`FOLLOW_QUIET`] reads without news.
    pub fn read(&mut self, row: &str) -> FollowStep {
        if !self.seen.iter().any(|s| s == row) {
            self.seen.push(String::from(row));
            self.quiet = 0;
            return FollowStep::Show;
        }
        self.quiet += 1;
        if self.quiet >= FOLLOW_QUIET { FollowStep::Done } else { FollowStep::Again }
    }

    /// The reader has not given the fresh read yet (a slow stick, or a data volume still being made). `page`: the
    /// page is up or a question hides it. While it is, the follow-up waits (the report thread runs for the page
    /// anyway); once the page ended for good it ends, so a reader that never reads again keeps no thread alive.
    /// MCP's text renews the row on every read of its own.
    pub fn unread(&self, page: bool) -> FollowStep {
        if page { FollowStep::Again } else { FollowStep::Done }
    }
}

#[cfg(test)]
mod tests;

//! STB: the sudo password, as Arch's /etc/shadow keeps it (one line `user:<yescrypt hash>:<day>:0:99999:7:::`), in
//! `\BITSOS2\auth\shadow` on the stick (`DIR`; fs-fat shows the folder root's alone, 0700/0600, as `\BITSOS2\mcp\`),
//! written whole to a new file and renamed over the old one (`store::FileKeep`). /bin/sudo and /bin/passwd read it
//! (set-uid root); the first password is set once, when none is kept: by `passwd --first` on the text console
//! (init runs it as root) or by bitscomp's first-start page through this service (`hub`, real input only). The
//! password never goes into a file or the journal; only its hash does. Nobody but root reads or changes the file,
//! and the assistant's tree not even as root (vfs's tree guard, crates/vfs/src/trash/guard.rs).

use crate::decide::Keep;
use crate::store::FileKeep;
use std::path::Path;
use std::time::Duration;

pub const DIR: &str = "/boot/BITSOS2/auth";
pub const NAME: &str = "shadow";
/// The account whose password sudo asks: Georg's (uid 1000, init's passwd names it `user`).
pub const ACCOUNT: &str = "user";
/// How long a reader waits for the stick at most (the service and sudo start after it mostly).
pub const STICK_WAIT: Duration = Duration::from_secs(15);

/// A password in memory: wiped when dropped, never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(zeroize::Zeroizing<Vec<u8>>);

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Secret {
        Secret(zeroize::Zeroizing::new(bytes))
    }
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The store on the stick (tests: any folder).
pub fn on_stick() -> FileKeep {
    FileKeep::on_stick(Path::new(DIR), Path::new(crate::store::MOUNT)).named(NAME)
}

/// `account`'s hash in a shadow text (None: no line, or a locked one: `!`, `*`, empty).
pub fn hash_of<'a>(text: &'a str, account: &str) -> Option<&'a str> {
    let h = text.lines().find_map(|l| l.strip_prefix(account)?.strip_prefix(':'))?.split(':').next()?;
    (!h.is_empty() && !h.starts_with('!') && !h.starts_with('*')).then_some(h)
}

/// The text with `account`'s line set to `hash`, changed on `day` (days since 1970, shadow's lastchg); other lines
/// stay as they are.
pub fn with_hash(text: &str, account: &str, hash: &str, day: i64) -> String {
    let mut out: String = text.lines().filter(|l| l.split(':').next() != Some(account)).map(|l| format!("{l}\n")).collect();
    out.push_str(&format!("{account}:{hash}:{day}:0:99999:7:::\n"));
    out
}

/// A new hash of `password` with 16 random bytes of salt (crypt_gensalt's).
pub fn new_hash(password: &Secret) -> Result<String, String> {
    let mut salt = [0u8; yescrypt::SALT_BYTES];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut salt).map_err(|_| String::from("no random bytes for the salt"))?;
    yescrypt::hash(password.bytes(), &salt).map_err(|e| format!("no hash could be made ({e:?})"))
}

pub fn today(unix_s: i64) -> i64 {
    unix_s.div_euclid(86_400)
}

/// The kept hash of `ACCOUNT` (None: no password set yet).
pub fn stored(keep: &FileKeep) -> Result<Option<String>, String> {
    Ok(keep.load_text(STICK_WAIT)?.as_deref().and_then(|t| hash_of(t, ACCOUNT)).map(String::from))
}

/// Why a first password is not set.
#[derive(Debug, PartialEq, Eq)]
pub enum NotSet {
    /// One is kept already: only `passwd` (with the current one) changes it.
    Exists,
    Empty,
    Failed(String),
}

impl NotSet {
    pub fn text(&self) -> String {
        match self {
            NotSet::Exists => String::from("a password is set already; passwd changes it"),
            NotSet::Empty => String::from("an empty password is not taken"),
            NotSet::Failed(why) => why.clone(),
        }
    }
}

/// The first password: set only when none is kept.
pub fn set_first(keep: &FileKeep, password: &Secret, now_unix: i64) -> Result<(), NotSet> {
    if password.bytes().is_empty() {
        return Err(NotSet::Empty);
    }
    let text = keep.load_text(STICK_WAIT).map_err(NotSet::Failed)?.unwrap_or_default();
    if hash_of(&text, ACCOUNT).is_some() {
        return Err(NotSet::Exists);
    }
    let h = new_hash(password).map_err(NotSet::Failed)?;
    keep.save(&with_hash(&text, ACCOUNT, &h, today(now_unix))).map_err(NotSet::Failed)
}

/// A new password for `ACCOUNT` in place of a kept one (passwd, after the current one was checked).
pub fn change(keep: &FileKeep, password: &Secret, now_unix: i64) -> Result<(), String> {
    if password.bytes().is_empty() {
        return Err(NotSet::Empty.text());
    }
    let text = keep.load_text(STICK_WAIT)?.unwrap_or_default();
    let h = new_hash(password)?;
    keep.save(&with_hash(&text, ACCOUNT, &h, today(now_unix)))
}

/// Whether `password` is `ACCOUNT`'s (the comparison takes the same time wherever it differs).
pub fn check(stored_hash: &str, password: &Secret) -> Result<bool, String> {
    yescrypt::verify(password.bytes(), stored_hash).map_err(|e| format!("the kept hash is not usable ({e:?})"))
}

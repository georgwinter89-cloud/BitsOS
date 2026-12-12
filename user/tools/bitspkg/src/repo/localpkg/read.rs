//! One read of a package file: the bytes counted and hashed, decoded for `inspect`'s checks and, for a plan that
//! may run, written into the copy on the way. The bytes checked are then the bytes installed: nobody can change
//! a copy in root's own folder between the check and the install, as the owner of `~/Downloads` could change the
//! file there. A reader's plan reads the same way without a copy, so it writes nothing.

use super::{SUFFIX, Scan};
use crate::fsx;
use crate::kind::{Kind, Refusal};
use crate::space::human;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// How many bytes pass between two calls of `tick` (the service's progress lines).
const TICK: u64 = 4 << 20;

/// Where package files are copied before they are planned and installed.
pub fn copies_dir(root: &Path) -> PathBuf {
    root.join("data/bitspkg/files")
}

/// A new copy for a package file of `size` bytes in `dir` (made 0700): a name no other copy has, also one an
/// earlier run left, and refused before a byte is written when the volume has no room for it.
pub fn new_copy(dir: &Path, size: u64, filename: &str) -> Result<(PathBuf, File), Refusal> {
    let unreadable = |e: String| Refusal::new(Kind::Unreadable, e);
    std::fs::create_dir_all(dir).and_then(|()| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))).map_err(|e| unreadable(fsx::err(dir, e)))?;
    let free = crate::repo::apply::free_space(dir).map_err(unreadable)?.1;
    if size > free {
        return Err(Refusal::new(Kind::Space, format!("{filename}: zu groß für den freien Platz ({} gebraucht, {} frei)", human(size), human(free))));
    }
    let mut n = 0u64;
    loop {
        let p = dir.join(format!("{n}{SUFFIX}"));
        match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p) {
            Ok(f) => return Ok((p, f)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(unreadable(fsx::err(&p, e))),
        }
    }
}

/// `take` into a new copy in `dir` (`new_copy`): the copy and what it is; a refused read leaves no copy.
pub fn take_copy(src: Box<dyn Read>, size: u64, filename: &str, dir: &Path, max_unpacked: u64, tick: Box<dyn FnMut(u64) -> bool>) -> Result<(PathBuf, super::Facts), Refusal> {
    let (copy, f) = new_copy(dir, size, filename)?;
    match take(src, size, filename, Some(f), max_unpacked, tick) {
        Ok(facts) => Ok((copy, facts)),
        Err(e) => {
            drop_copy(&copy);
            Err(e)
        }
    }
}

pub fn drop_copy(p: &Path) {
    fsx::drop_file(p, "pkg.file.copy_left");
}

/// The state of one read; shared by the decoder's reader and the drain after it.
struct Pass {
    src: Box<dyn Read>,
    /// Bytes still taken: the size said before the first byte, and one more to tell a file that grew.
    left: u64,
    h: Sha256,
    n: u64,
    copy: Option<File>,
    tick: Box<dyn FnMut(u64) -> bool>,
    told: u64,
    /// Why the read stopped, when it was not the package's bytes (the source, the copy, nobody waits).
    stop: Option<Refusal>,
    filename: String,
}

impl Pass {
    fn halt(&mut self, kind: Kind, why: String) -> io::Error {
        let e = io::Error::other(why.clone());
        self.stop = Some(Refusal::new(kind, format!("{}: {why}", self.filename)));
        e
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(s) = &self.stop {
            return Err(io::Error::other(s.text.clone()));
        }
        let want = buf.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        if want == 0 {
            return Ok(0);
        }
        let k = loop {
            match self.src.read(&mut buf[..want]) {
                Ok(k) => break k,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(self.halt(Kind::Unreadable, format!("nicht lesbar ({e})"))),
            }
        };
        self.h.update(&buf[..k]);
        self.n += k as u64;
        self.left -= k as u64;
        if let Some(c) = &mut self.copy
            && let Err(e) = c.write_all(&buf[..k])
        {
            return Err(self.halt(Kind::Unreadable, format!("die Kopie ist nicht schreibbar ({e})")));
        }
        if k == 0 || self.n - self.told >= TICK {
            self.told = self.n;
            if !(self.tick)(self.n) {
                return Err(self.halt(Kind::Other, "niemand wartet mehr auf den Plan; abgebrochen".into()));
            }
        }
        Ok(k)
    }
}

#[derive(Clone)]
struct Shared(Rc<RefCell<Pass>>);

impl Read for Shared {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.borrow_mut().read(buf)
    }
}

/// The package file `src` of `size` bytes (as its opener said before the first byte), named `filename` for
/// Georg: read once to its end, written into `copy` on the way, unpacking at most `max_unpacked` bytes. `tick`
/// hears the bytes read so far every few MiB; false stops the read. A file that grew or shrank while it was read
/// is refused.
pub fn take(src: Box<dyn Read>, size: u64, filename: &str, copy: Option<File>, max_unpacked: u64, tick: Box<dyn FnMut(u64) -> bool>) -> Result<super::Facts, Refusal> {
    if !super::is_package_file(filename) {
        return Err(Refusal::new(Kind::Package, format!("{filename}: keine Paketdatei (ein Programm kommt als …{SUFFIX})")));
    }
    let pass = Shared(Rc::new(RefCell::new(Pass { src, left: size.saturating_add(1), h: Sha256::new(), n: 0, copy, tick, told: 0, stop: None, filename: filename.to_string() })));
    let (a, mut b) = (pass.clone(), pass.clone());
    // A decoder's panic on a stranger's bytes ends as a refusal, never as a crash (as apply's unpack).
    let scanned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || super::scan(a, max_unpacked)))
        .unwrap_or_else(|_| Err("der Entpacker brach ab".into()))
        .and_then(|s| io::copy(&mut b, &mut io::sink()).map(|_| s).map_err(|e| e.to_string()));
    let mut p = pass.0.borrow_mut();
    if let Some(r) = p.stop.take() {
        return Err(r);
    }
    let s: Scan = scanned.map_err(|e| Refusal::new(Kind::Package, format!("{filename}: keine lesbare Paketdatei ({e})")))?;
    if p.n != size {
        return Err(Refusal::new(Kind::Unreadable, format!("{filename}: {} statt {size} Bytes gelesen: die Datei änderte sich beim Lesen", p.n)));
    }
    if let Some(c) = p.copy.take() {
        c.sync_all().map_err(|e| Refusal::new(Kind::Unreadable, format!("{filename}: die Kopie ist nicht gesichert ({e})")))?;
    }
    let sha256 = crate::names::hex(&std::mem::take(&mut p.h).finalize());
    super::facts(s, filename, size, sha256)
}

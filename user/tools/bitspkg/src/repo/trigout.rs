//! The hooks' outputs as root reads them (RV-6, audit B1): a hook runs as the program uid, the same uid as the
//! desktop, so root never walks a path below its output folder. Root opens the folder once, before the run, and
//! hands that descriptor to bitsrun; afterwards every output is opened below the held descriptor one name at a
//! time without following a link (usys::beneath, Linux's RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS), and checked on
//! the open file. The work folder `.trig` around the output folders is root's alone (0700), so no other process of
//! that uid reaches them by a path either. One route stays, as on Linux: a process of the same uid may open the
//! hook process's descriptor 3 through /proc/<pid>/fd (fs/proc/fd.c asks PTRACE_MODE_READ_FSCREDS, which Yama never
//! gates); only another uid for the hooks would close it, and RV-6 keeps theirs. It reaches that uid's own outputs,
//! which root reads link-safe and bounded by the length it checked (`Output::reader`).

use crate::fsx::err;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use usys::beneath::{self, O_DIRECTORY, O_PLAIN, O_RDONLY};

/// A trigger's output file is bounded like a manifest's input (R1: one input's bound).
pub const OUTPUT_MAX: u64 = 512 << 20;
const ENOENT: usys::Errno = usys::ENOENT;

/// A folder root holds open: a run's output folder, or the work folder with the runs' stdout files.
#[derive(Clone, Debug)]
pub struct Held {
    fd: Arc<OwnedFd>,
    /// For messages only; never opened again.
    path: PathBuf,
}

/// One output file: a name below a held folder.
#[derive(Clone, Debug)]
pub struct Output {
    dir: Held,
    rel: String,
}

impl PartialEq for Output {
    fn eq(&self, o: &Output) -> bool {
        Arc::ptr_eq(&self.dir.fd, &o.dir.fd) && self.rel == o.rel
    }
}

impl Held {
    /// The folder `path`, never through a last link.
    pub fn open(path: &Path) -> Result<Held, String> {
        let fd = beneath::dir(path).map_err(|e| err(path, e))?;
        Ok(Held { fd: Arc::new(fd), path: path.to_path_buf() })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// A descriptor of its own for a child (the run's bitsrun), the same open folder.
    pub fn handed(&self) -> Result<OwnedFd, String> {
        self.fd.try_clone().map_err(|e| err(&self.path, e))
    }

    /// The output `rel` without a look at it (a file root made itself, the run's stdout).
    pub fn output(&self, rel: &str) -> Output {
        Output { dir: self.clone(), rel: rel.to_string() }
    }

    /// The regular file `rel` the tool made (never a link it left there, never one with a second name).
    pub fn made(&self, rel: &str) -> Result<Output, String> {
        let o = self.output(rel);
        o.open()?;
        Ok(o)
    }

    /// Every regular file below the folder `rel` (names relative to it), for tools that write a whole folder;
    /// `skip`: relative names left out with all below them.
    pub fn files_below(&self, rel: &str, skip: &[&str]) -> Result<Vec<(String, Output)>, String> {
        let top = beneath::walk(self.fd(), rel, O_RDONLY | O_DIRECTORY).map_err(|e| err(&self.path.join(rel), e))?;
        let base = self.path.join(rel);
        let mut out = Vec::new();
        let mut bad = None;
        let mut seen = |r: &Path, st: &usys::Stat| {
            if st.file_type() == "regular" {
                match r.to_str() {
                    Some(n) => out.push((n.to_string(), self.output(&format!("{rel}/{n}")))),
                    None => bad = Some(err(&base.join(r), "Name ist kein UTF-8")),
                }
            }
        };
        walk_below(top, &base, skip, &mut seen, &mut |p, e| Err(err(p, e)))?;
        if let Some(b) = bad {
            return Err(b);
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    /// What the folder holds on the disk while the tool writes (the output cap), never through a link: a regular
    /// file weighs its length or its blocks, whichever is more (root copies it whole); every other entry, folders
    /// too, its blocks. A name gone since the listing weighs nothing; any other failed look is an error, so the cap
    /// never counts less than is there.
    pub fn bytes(&self) -> Result<u64, String> {
        let top = self.handed()?;
        let mut sum = 0u64;
        let mut seen = |_: &Path, st: &usys::Stat| {
            let blocks = (st.blocks.max(0) as u64).saturating_mul(512);
            let w = if st.file_type() == "regular" { blocks.max(st.size.max(0) as u64) } else { blocks };
            sum = sum.saturating_add(w);
        };
        walk_below(top, &self.path, &[], &mut seen, &mut |p, e| if e == ENOENT { Ok(()) } else { Err(err(p, e)) })?;
        Ok(sum)
    }
}

/// One folder of `walk_below`: its descriptor, its name relative to the top, the names still to look at.
struct Level {
    fd: OwnedFd,
    rel: PathBuf,
    names: std::vec::IntoIter<std::ffi::OsString>,
}

/// Every entry below the folder `top` (`at`: its path, for messages only), depth first, never through a link: `seen`
/// gets its name relative to `top` and its look; `skip` leaves names out with all below them. Only the folders on
/// the way down are held open, so a wide folder costs no descriptors; a deep one costs one per level. A failed
/// listing, look or open goes to `failed`, which ends the walk with an error or lets it go on.
fn walk_below(
    top: OwnedFd,
    at: &Path,
    skip: &[&str],
    seen: &mut dyn FnMut(&Path, &usys::Stat),
    failed: &mut dyn FnMut(&Path, usys::Errno) -> Result<(), String>,
) -> Result<(), String> {
    let first = match beneath::names(top.as_fd()) {
        Ok(n) => n,
        Err(e) => return failed(at, e),
    };
    let mut stack = vec![Level { fd: top, rel: PathBuf::new(), names: first.into_iter() }];
    while let Some(lv) = stack.last_mut() {
        let Some(name) = lv.names.next() else {
            stack.pop();
            continue;
        };
        let r = lv.rel.join(&name);
        if skip.iter().any(|s| Path::new(s) == r) {
            continue;
        }
        let st = match beneath::look(lv.fd.as_fd(), &name) {
            Ok(st) => st,
            Err(e) => {
                failed(&at.join(&r), e)?;
                continue;
            }
        };
        seen(&r, &st);
        if st.file_type() != "directory" {
            continue;
        }
        let sub = beneath::at(lv.fd.as_fd(), &name, O_RDONLY | O_DIRECTORY).and_then(|fd| Ok((beneath::names(fd.as_fd())?, fd)));
        match sub {
            Ok((names, fd)) => stack.push(Level { fd, rel: r, names: names.into_iter() }),
            Err(e) => failed(&at.join(&r), e)?,
        }
    }
    Ok(())
}

impl Output {
    pub fn rel(&self) -> &str {
        &self.rel
    }

    /// The file for reading: no link anywhere on the way, a regular file with one name, at most OUTPUT_MAX; the
    /// checks are made on the open file, so a swap after them changes nothing. With its length at the check.
    fn open(&self) -> Result<(File, u64), String> {
        let at = self.dir.path.join(&self.rel);
        let f = File::from(beneath::walk(self.dir.fd(), &self.rel, O_RDONLY | O_PLAIN).map_err(|e| match e {
            ENOENT => err(&at, "nicht erzeugt"),
            e => err(&at, e),
        })?);
        let md = f.metadata().map_err(|e| err(&at, e))?;
        if !md.is_file() || md.nlink() != 1 || md.len() > OUTPUT_MAX {
            return Err(err(&at, "keine gewöhnliche Datei mit einem Namen oder größer als 512 MiB"));
        }
        Ok((f, md.len()))
    }

    /// The bytes root copies: exactly the length checked at the open. A process of the tool's uid may still hold
    /// the file open for writing (a child of the tool, or one that opened it through /proc): a file that grows or
    /// shrinks while root reads it is refused, so what is stored is what was checked.
    pub fn reader(&self) -> Result<Checked, String> {
        let (f, len) = self.open()?;
        Ok(Checked { f: f.take(len.saturating_add(1)), len, got: 0, at: self.dir.path.join(&self.rel) })
    }
}

/// An output being read, bounded by its checked length (`Output::reader`).
pub struct Checked {
    f: std::io::Take<File>,
    len: u64,
    got: u64,
    at: PathBuf,
}

impl Checked {
    /// Like `Read::read`; 0 only once exactly the checked length came through.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        let n = self.f.read(buf).map_err(|e| err(&self.at, e))?;
        self.got += n as u64;
        if self.got > self.len || (n == 0 && self.got != self.len) {
            return Err(err(&self.at, format!("änderte sich beim Lesen ({} Bytes geprüft): abgelehnt", self.len)));
        }
        Ok(n)
    }
}

#[cfg(test)]
#[path = "trigout_tests.rs"]
mod tests;

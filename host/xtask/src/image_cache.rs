//! Wave 59, speed-up 1: the initramfs is built once per content of its inputs and kept below the worktree's
//! target (`target/xtask/initrd-cache/<key>.cpio`), so the gate's ~78 images of the same content build it once.
//! The key is the SHA-256 of a text naming every input with its content: the entries made outside the package
//! (programs, links, the kernel's symbols, ...) as they are, and every file, folder, answer and variable the
//! package part reads (`package::key_inputs`). A file counts by its path, size and a 64-bit hash of its bytes
//! (std's SipHash: about 5 GB/s against SHA-256's 0.35, and the stick's trees alone are 3.5 GB); never by a
//! time. The xtask binary is an input too, so a change of the code that makes the bytes is a new key.
//! Only a build that ended without an error or a warning is kept; its notes are kept with it and said again on
//! every hit. The `initrd key:` line goes to stderr: scenario scripts keep only the last stdout line of an image.
use crate::cpio;
use crate::util::*;
use std::path::{Path, PathBuf};

/// How many keys stay: debug and release, ktest and plain kernels, and a lean or versioned image beside them.
const KEEP: usize = 6;

enum Item {
    Line(String),
    /// A file by its path (`with_path`) or only by its bytes (the keyring that judges: two folders, one content).
    File { label: String, path: PathBuf, with_path: bool },
}

/// The inputs of one initramfs, in the order they were named.
#[derive(Default)]
pub struct Inputs {
    items: Vec<Item>,
    /// Paths below it are named relative to it: the key is then the same in every worktree.
    base: Option<PathBuf>,
}

impl Inputs {
    /// Inputs whose paths are named relative to `root` (a key that is written into what it keys, AS-4's still pictures).
    pub fn below(root: &Path) -> Inputs {
        Inputs { items: Vec::new(), base: Some(root.to_path_buf()) }
    }

    pub fn value(&mut self, label: &str, v: impl std::fmt::Display) {
        self.items.push(Item::Line(format!("value {label} {v}")));
    }

    pub fn file(&mut self, label: impl Into<String>, path: &Path) {
        self.items.push(Item::File { label: label.into(), path: path.to_path_buf(), with_path: true });
    }

    pub fn content(&mut self, label: impl Into<String>, path: &Path) {
        self.items.push(Item::File { label: label.into(), path: path.to_path_buf(), with_path: false });
    }

    /// Every file below `dir` in sorted order (links followed, as the readers follow them); a folder that is not
    /// there is one line saying so.
    pub fn tree(&mut self, label: &str, dir: &Path) -> Result<(), String> {
        let Some(mut es) = list_dir_if_there(dir)? else {
            let shown = self.base.as_deref().and_then(|b| dir.strip_prefix(b).ok()).unwrap_or(dir);
            self.items.push(Item::Line(format!("absent {label} {}", shown.display())));
            return Ok(());
        };
        es.sort_by_key(|e| e.file_name());
        for e in es {
            let p = e.path();
            if p.is_dir() {
                self.tree(label, &p)?;
            } else {
                self.file(label, &p);
            }
        }
        Ok(())
    }

    pub fn entries(&mut self, label: &str, es: &[cpio::Entry]) {
        for e in es {
            self.items.push(Item::Line(format!("entry {label} {} {:o} {} {:016x}", e.name, e.mode, e.data.len(), h64(&e.data))));
        }
    }

    /// The text and its SHA-256. A file that cannot be read is a line saying so: the build then meets it and
    /// reports it as it always did.
    pub fn key(self) -> Key {
        let files: Vec<&Path> = self.items.iter().filter_map(|i| if let Item::File { path, .. } = i { Some(path.as_path()) } else { None }).collect();
        let mut sums = par_map(&files, |p| std::fs::read(p).map(|d| (d.len(), h64(&d)))).into_iter();
        let mut text = String::new();
        for i in self.items {
            match i {
                Item::Line(l) => text.push_str(&l),
                Item::File { label, path, with_path } => {
                    let shown = self.base.as_deref().and_then(|b| path.strip_prefix(b).ok()).unwrap_or(&path);
                    let at = if with_path { format!("{} ", shown.display()) } else { String::new() };
                    match sums.next().expect("one sum per file") {
                        Ok((n, h)) => text.push_str(&format!("file {label} {at}{n} {h:016x}")),
                        Err(e) => text.push_str(&format!("unreadable {label} {at}{:?}", e.kind())),
                    }
                }
            }
            text.push('\n');
        }
        Key { hex: bitsos_install::sha::hex(text.as_bytes()), text }
    }
}

pub struct Key {
    pub hex: String,
    text: String,
}

/// What a kept initramfs was: its size, its hash and the notes its build said.
struct Meta {
    size: usize,
    hash: u64,
    notes: Vec<String>,
}

impl Meta {
    fn text(&self) -> String {
        let mut s = format!("size {}\nh64 {:016x}\n", self.size, self.hash);
        for n in &self.notes {
            s.push_str(&format!("note {n}\n"));
        }
        s
    }

    fn parse(t: &str) -> Option<Meta> {
        let mut l = t.lines();
        let size = l.next()?.strip_prefix("size ")?.parse().ok()?;
        let hash = u64::from_str_radix(l.next()?.strip_prefix("h64 ")?, 16).ok()?;
        let notes = l.map(|n| n.strip_prefix("note ").map(String::from)).collect::<Option<_>>()?;
        Some(Meta { size, hash, notes })
    }
}

pub fn dir(root: &Path) -> PathBuf {
    xdir(root).join("initrd-cache")
}

/// The kept initramfs of `key`, or the one `build` makes (kept when it neither failed nor warned). One build at a
/// time per worktree: parallel scenario chains ask for the same key at once, and the first one builds it.
pub fn get_or_build(root: &Path, key: &Key, build: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
    let d = dir(root);
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let lock_path = d.join("lock");
    // Held to the end: lookup, build and the kept files are one step.
    let _lock = lock_file(&lock_path)?;
    let at = |ext: &str| d.join(format!("{}.{ext}", key.hex));
    match kept(&at("cpio"), &at("meta")) {
        Ok(Some((bytes, meta))) => {
            eprintln!("initrd key: {} (hit)", key.hex);
            for n in &meta.notes {
                eprintln!("xtask: note: {n}");
            }
            // The newest stay when old keys go.
            report(std::fs::File::options().write(true).open(at("meta")).and_then(|f| f.set_modified(std::time::SystemTime::now())), || format!("cannot mark {} as used", at("meta").display()));
            return Ok(bytes);
        }
        Ok(None) => {}
        Err(why) => eprintln!("initrd cache: {why}; built again"),
    }
    let changed = changed_since_last(&d, &key.text);
    let warned = warnings_printed();
    super::package::take_notes();
    let t = std::time::Instant::now();
    let bytes = build()?;
    let notes = super::package::take_notes();
    let took = format!("built in {:.1} s{changed}", t.elapsed().as_secs_f64());
    if warnings_printed() != warned {
        eprintln!("initrd key: {} (miss, {took}; not kept: the build warned)", key.hex);
        return Ok(bytes);
    }
    let meta = Meta { size: bytes.len(), hash: h64(&bytes), notes };
    write_whole(&at("cpio"), &bytes)?;
    write_whole(&at("inputs"), key.text.as_bytes())?;
    write_whole(&at("meta"), meta.text().as_bytes())?;
    eprintln!("initrd key: {} (miss, {took})", key.hex);
    prune(&d);
    Ok(bytes)
}

/// The bytes and record of a kept initramfs; None when there is none; an error when the file does not match its
/// record (cut short, changed by hand), which the caller reports and builds again.
fn kept(cpio: &Path, meta: &Path) -> Result<Option<(Vec<u8>, Meta)>, String> {
    let Some(text) = read_or_absent(meta)? else { return Ok(None) };
    let m = Meta::parse(&text).ok_or_else(|| format!("{}: not a record of a kept initramfs", meta.display()))?;
    let bytes = absent(std::fs::read(cpio)).map_err(|e| format!("{}: {e}", cpio.display()))?.ok_or_else(|| format!("{} is gone, its record is there", cpio.display()))?;
    if bytes.len() != m.size || h64(&bytes) != m.hash {
        return Err(format!("{} has {} bytes of hash {:016x}, its record says {} bytes of {:016x}", cpio.display(), bytes.len(), h64(&bytes), m.size, m.hash));
    }
    Ok(Some((bytes, m)))
}

/// The records of the kept keys, newest first.
fn by_age(d: &Path) -> Vec<(std::time::SystemTime, PathBuf)> {
    let mut v: Vec<_> = entries_reported(d)
        .into_iter()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "meta"))
        .filter_map(|p| report(std::fs::metadata(&p).and_then(|m| m.modified()), || format!("cannot stat {}", p.display())).map(|t| (t, p)))
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v
}

/// Why this key is new: how many input lines differ from the newest kept key's, and the first of them.
fn changed_since_last(d: &Path, text: &str) -> String {
    let Some((_, meta)) = by_age(d).into_iter().next() else { return String::new() };
    let inputs = meta.with_extension("inputs");
    let Some(old) = report(read_or_absent(&inputs), || format!("the inputs of {}", meta.display())).flatten() else { return String::new() };
    let old: std::collections::HashSet<&str> = old.lines().collect();
    let new: Vec<&str> = text.lines().filter(|l| !old.contains(l)).collect();
    let first: Vec<String> = new.iter().take(3).map(|l| l.chars().take(120).collect()).collect();
    let name = meta.file_stem().map(|s| s.to_string_lossy().chars().take(12).collect::<String>()).unwrap_or_default();
    format!("; {} inputs differ from {name}: {}", new.len(), first.join(" | "))
}

/// Takes away all but the KEEP newest keys, and what a stopped run left half-written (the lock is held: nobody
/// else writes here now).
fn prune(d: &Path) {
    let keep: Vec<String> = by_age(d).into_iter().take(KEEP).filter_map(|(_, p)| p.file_stem().map(|s| s.to_string_lossy().into_owned())).collect();
    for e in entries_reported(d) {
        let p = e.path();
        let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let tmp = p.extension().is_some_and(|x| x.to_string_lossy().starts_with("tmp"));
        if p.file_name().is_some_and(|n| n == "lock") || (keep.contains(&stem) && !tmp) {
            continue;
        }
        report(std::fs::remove_file(&p), || format!("cannot remove the old {}", p.display()));
    }
}

#[cfg(test)]
#[path = "image_cache_tests.rs"]
mod tests;

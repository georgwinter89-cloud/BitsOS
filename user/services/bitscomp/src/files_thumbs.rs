//! Wave 63 (Georg 28.11.): thumbnails of JPEG pictures in both looks (the Windows look's large icons and tiles,
//! the BitsOS look's Symbole and its information panel) and in "Beide vergleichen". Each is decoded by BitsOS's own
//! reader (icon_jpeg) on an engine thread of the view's process, never on the page's thread, as many at once as
//! the processor has threads; how much memory a decode may take follows from the picture's own header, weighed
//! against what the machine has free now (half of MemAvailable, shared by the decodes that may run at once), never
//! a fixed pixel limit; a photo far larger than
//! its thumbnail is decoded at an eighth (DC only). A thumbnail is kept by its file's path, change time and size,
//! so a new listing decodes nothing again; the view keeps as many as three screens of them show. Its pixels go to
//! bitscomp once in a frame of their own (`ToDesk::Thumb`), and the looks name them by id: bitscomp keeps those
//! the latest look names, the view knows which those are. A file that cannot be read keeps its icon, with one
//! line in the journal.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::icon_jpeg::{self as jpeg, Scale};
use crate::icon_png::Argb;

/// A picture as it is on disk now: its path, its change time and its size.
pub type Key = (PathBuf, SystemTime, u64);

/// The largest place a thumbnail is drawn in (design px: the BitsOS look's information panel); it is decoded for
/// this times the board's scale.
pub const BOX: (f32, f32) = (264.0, 198.0);

/// The view's thumbnails.
#[derive(Debug, Default)]
pub struct Thumbs {
    /// Decoded: its id, its pixels, and the pass it was last wanted in.
    kept: HashMap<Key, (u64, Arc<Argb>, u64)>,
    /// Refused (the reason was said once): not tried again while the file stays as it is.
    failed: HashSet<Key>,
    running: HashSet<Key>,
    next: u64,
    pass: u64,
    /// The ids bitscomp holds now: those of the last look sent.
    pub sent: HashSet<u64>,
    /// The pictures the looks built since the last pass asked for (`ask`), in their order.
    asked: std::cell::RefCell<Vec<Key>>,
}

/// The pixels bitscomp holds of one view, by id (files_page keeps them, the drawing reads them).
pub type Pics = HashMap<u64, Arc<Argb>>;

/// Whether `name` is a JPEG by its extension (the reader checks the bytes).
pub fn is_jpeg(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, x)| !stem.is_empty() && ["jpg", "jpeg", "jpe", "jfif"].iter().any(|j| x.eq_ignore_ascii_case(j)))
}

impl Thumbs {
    /// The id of `key`'s thumbnail, once it is decoded; a look being built asks, and the next pass decodes what it
    /// asked for and has not.
    pub fn ask(&self, key: Key) -> Option<u64> {
        let id = self.kept.get(&key).map(|k| k.0);
        self.asked.borrow_mut().push(key);
        id
    }

    /// What the looks asked for since the last pass, each once.
    pub fn take_asked(&self) -> Vec<Key> {
        let mut seen = HashSet::new();
        self.asked.take().into_iter().filter(|k| seen.insert(k.clone())).collect()
    }

    pub fn pixels(&self, id: u64) -> Option<Arc<Argb>> {
        self.kept.values().find(|k| k.0 == id).map(|k| k.1.clone())
    }

    /// A pass over what the look shows (`wanted`): those not decoded yet that may start now (at most `threads`
    /// running), and the kept ones beyond three times as many as are wanted go (the least recently wanted first).
    pub fn plan(&mut self, wanted: &[Key], threads: usize) -> Vec<Key> {
        self.pass += 1;
        for k in wanted {
            if let Some(e) = self.kept.get_mut(k) {
                e.2 = self.pass;
            }
        }
        let room = 3 * wanted.len();
        if self.kept.len() > room {
            let mut by_age: Vec<(u64, Key)> = self.kept.iter().map(|(k, e)| (e.2, k.clone())).collect();
            by_age.sort_by_key(|(age, _)| *age);
            for (_, k) in by_age.into_iter().take(self.kept.len() - room) {
                self.kept.remove(&k);
            }
        }
        let mut start = Vec::new();
        for k in wanted {
            if self.running.len() >= threads.max(1) {
                break;
            }
            if !self.kept.contains_key(k) && !self.failed.contains(k) && !self.running.contains(k) {
                self.running.insert(k.clone());
                start.push(k.clone());
            }
        }
        start
    }

    /// A decode came back; the reason of a refusal is said once.
    pub fn done(&mut self, key: Key, r: Result<Argb, String>) {
        self.running.remove(&key);
        match r {
            Ok(img) => {
                self.next += 1;
                self.kept.insert(key, (self.next, Arc::new(img), self.pass));
            }
            Err(why) => {
                eprintln!("bitscomp files: no thumbnail of {}: {why}", key.0.display());
                self.failed.insert(key);
            }
        }
    }

    /// The thumbnails bitscomp does not hold yet of those a look names (`ids`), to be sent before it; `sent` then
    /// is that look's.
    pub fn to_send(&mut self, ids: HashSet<u64>) -> Vec<(u64, Arc<Argb>)> {
        let new: Vec<(u64, Arc<Argb>)> = ids.iter().filter(|id| !self.sent.contains(id)).filter_map(|&id| self.pixels(id).map(|p| (id, p))).collect();
        // An id whose pixels went meanwhile is not named by the look (it was built from the same state).
        self.sent = ids;
        new
    }
}

impl crate::files_model::View {
    /// Whether the items on screen show thumbnails: the Windows look's large icons and tiles, the BitsOS look's
    /// Symbole (Kompakt's and the details' rows keep their small icons).
    pub(crate) fn item_thumbs(&self) -> bool {
        use crate::files_look::Mode;
        matches!((self.bits.is_some(), self.mode), (false, Mode::Icons | Mode::Tiles) | (true, Mode::Icons))
    }

    /// The thumbnail id of a JPEG file (asked for: decoded on the next pass when it is not yet).
    pub(crate) fn thumb_of(&self, kind: bitsfiles::EntryKind, name: &str, path: &Path, modified: SystemTime, size: u64) -> Option<u64> {
        (kind == bitsfiles::EntryKind::File && is_jpeg(name)).then(|| self.thumbs.ask((path.to_path_buf(), modified, size))).flatten()
    }

    /// The thumbnails' size in physical px at this window's scale.
    pub fn thumb_box(&self) -> (u32, u32) {
        let k = self.geo.as_ref().map_or(1.0, |g| g.board as f32);
        ((BOX.0 * k).round() as u32, (BOX.1 * k).round() as u32)
    }
}

/// The ids a Windows look names.
pub fn ids_of(look: &crate::files_look::Look) -> HashSet<u64> {
    let mut ids = HashSet::new();
    if let crate::files_look::Content::Items(it) = &look.content {
        ids.extend(it.items.iter().filter_map(|i| i.thumb));
    }
    if let Some(q) = look.copy.as_ref().and_then(|c| c.question.as_ref()) {
        ids.extend([q.pictures.0, q.pictures.1].into_iter().flatten());
    }
    ids
}

/// The ids a BitsOS look names.
pub fn ids_of_bits(look: &crate::files_bits_look::BitsLook) -> HashSet<u64> {
    let mut ids: HashSet<u64> = look.panes.iter().flat_map(|p| p.items.items.iter().filter_map(|i| i.thumb)).collect();
    ids.extend(look.info.as_ref().and_then(|i| i.thumb));
    if let Some(q) = look.card.as_ref().and_then(|c| c.question.as_ref()) {
        ids.extend([q.pictures.0, q.pictures.1].into_iter().flatten());
    }
    ids
}

/// How much one of `at_once` decodes may take now: half of what the machine has free (MemAvailable), shared.
pub fn memory_now(at_once: usize) -> Result<u64, String> {
    let text = std::fs::read_to_string("/proc/meminfo").map_err(|e| format!("/proc/meminfo: {e}"))?;
    let m = crate::sys_parse::meminfo(&text).ok_or_else(|| "/proc/meminfo nennt keinen freien Speicher".to_string())?;
    Ok(m.available / 2 / at_once.max(1) as u64)
}

/// The scale a picture of `h` is decoded at for a thumbnail of `bx` (physical px): an eighth when that still
/// covers the thumbnail, never larger than the picture itself.
pub fn scale_for(h: &jpeg::Header, bx: (u32, u32)) -> Scale {
    let f = (bx.0 as f64 / h.w as f64).min(bx.1 as f64 / h.h as f64).min(1.0);
    let (tw, th) = ((h.w as f64 * f).round() as u32, (h.h as f64 * f).round() as u32);
    let (ew, eh) = h.size_at(Scale::Eighth);
    if ew >= tw && eh >= th { Scale::Eighth } else { Scale::Full }
}

/// The thumbnail of the JPEG `bytes` for `bx` (physical px), when its decode needs no more than `memory` bytes
/// beside the file itself.
pub fn thumbnail(bytes: &[u8], bx: (u32, u32), memory: u64) -> Result<Argb, String> {
    let h = jpeg::header(bytes)?;
    let s = scale_for(&h, bx);
    let need = jpeg::need(&h, s) + bytes.len() as u64;
    if need > memory {
        return Err(format!("das Bild ({}x{}) bräuchte {} MB, frei sind {} MB", h.w, h.h, need >> 20, memory >> 20));
    }
    let img = jpeg::decode(bytes, s)?;
    Ok(crate::icon_png::fit(&img, bx.0.min(h.w), bx.1.min(h.h)))
}

/// Reads and decodes `key`'s picture (on an engine thread, one of `at_once`): a plain file only (a FIFO named *.jpg
/// would make open wait), not larger than the memory there is.
pub fn make(key: &Key, bx: (u32, u32), at_once: usize) -> Result<Argb, String> {
    let memory = memory_now(at_once)?;
    let bytes = read(&key.0, memory)?;
    thumbnail(&bytes, bx, memory)
}

fn read(path: &Path, memory: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC).open(path).map_err(|e| e.to_string())?;
    let m = f.metadata().map_err(|e| e.to_string())?;
    if !m.is_file() {
        return Err("keine gewöhnliche Datei".into());
    }
    if m.len() > memory {
        return Err(format!("die Datei ({} MB) ist größer als der freie Speicher ({} MB)", m.len() >> 20, memory >> 20));
    }
    let mut v = Vec::with_capacity(m.len() as usize);
    f.read_to_end(&mut v).map_err(|e| e.to_string())?;
    Ok(v)
}

#[cfg(test)]
#[path = "files_thumbs_tests.rs"]
pub(crate) mod tests;

//! A program window's pictures: PNG or JPEG bytes from the look (at most 4 MiB), or a file below the program's own
//! data folder `/data/appdata/<window id>`, opened one name at a time and never through a link (usys::beneath), so
//! a path cannot leave that folder. They are decoded by the icon and thumbnail decoders bitscomp has (icon_png,
//! files_thumbs' JPEG with its memory check) on a thread of their own, never on the desktop's loop; the window shows
//! a placeholder until a picture is there, and the alt text with "Bild fehlt" when it cannot be. A window has at
//! most one picture at the thread; the next goes when it is done, chosen from what the look names then, so a source
//! the look dropped or replaced meanwhile is never decoded (a program cannot pile up work, and memory, in the
//! desktop, whether it changes a part's source or its parts' ids).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use progwin::{Node, Source};
use smithay::reexports::calloop::LoopHandle;
use smithay::reexports::calloop::channel::{self, Event as Ch};

use crate::icon_png::Argb;
use crate::state::App;

/// Where the programs' data folders lie (the spec's /data/appdata/<name>, 0700, the session's uid).
pub const APPDATA: &str = "/data/appdata";
/// The largest picture kept, physical px a side: a window's width at most (4 MB of pixels).
pub const BOX: (u32, u32) = (1024, 1024);

/// One picture to decode: the link and part it is for, which source (`key`), and the source.
pub struct Job {
    pub link: u64,
    pub id: String,
    pub key: u64,
    pub source: Source,
    pub window: String,
}

pub struct Done {
    pub link: u64,
    pub id: String,
    pub key: u64,
    pub result: Result<Argb, String>,
}

/// A picture of a window: the source it was asked for and how far it is.
#[derive(Clone, Debug)]
pub enum Pic {
    Waiting(u64),
    Ready(u64, Arc<Argb>),
    Failed(u64),
}

impl Pic {
    pub fn key(&self) -> u64 {
        match self {
            Pic::Waiting(k) | Pic::Ready(k, _) | Pic::Failed(k) => *k,
        }
    }
}

/// The decoding thread's queue (None until started, or when it could not start: the pictures then fail with that
/// reason). The thread is the only reader of the queue; a test stands in for it at the same channel.
#[derive(Default)]
pub struct Decoder {
    pub(crate) tx: Option<mpsc::Sender<Job>>,
}

/// A source's key: a new source under the same part id is a new picture.
pub fn key_of(s: &Source) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    match s {
        Source::File(p) => (0u8, p).hash(&mut h),
        Source::Bytes(b) => (1u8, b).hash(&mut h),
    }
    h.finish()
}

/// The bytes of `rel` below `dir`: never through a link, never out of `dir`, a plain file of at most 4 MiB.
pub fn read_beneath(dir: &Path, rel: &str) -> Result<Vec<u8>, String> {
    use usys::beneath::{O_PLAIN, O_RDONLY, dir as open_dir, walk};
    let d = open_dir(dir.as_os_str()).map_err(|e| format!("{}: {e}", dir.display()))?;
    let fd = walk(d.as_fd(), rel, O_RDONLY | O_PLAIN).map_err(|e| format!("{rel}: {e}"))?;
    let f = std::fs::File::from(fd);
    let m = f.metadata().map_err(|e| format!("{rel}: {e}"))?;
    if !m.is_file() {
        return Err(format!("{rel} is no plain file"));
    }
    if m.len() > progwin::check::MAX_IMAGE as u64 {
        return Err(format!("{rel} is larger than {} MiB", progwin::check::MAX_IMAGE >> 20));
    }
    let mut v = Vec::with_capacity(m.len() as usize);
    f.take(progwin::check::MAX_IMAGE as u64 + 1).read_to_end(&mut v).map_err(|e| format!("{rel}: {e}"))?;
    Ok(v)
}

/// A PNG's or JPEG's pixels, at most `BOX`; anything else is refused.
pub fn pixels(b: &[u8]) -> Result<Argb, String> {
    if b.starts_with(b"\x89PNG") {
        let img = crate::icon_png::decode(b)?;
        Ok(crate::icon_png::fit(&img, BOX.0.min(img.w), BOX.1.min(img.h)))
    } else if b.starts_with(&[0xff, 0xd8]) {
        crate::files_thumbs::thumbnail(b, BOX, crate::files_thumbs::memory_now(1)?)
    } else {
        Err("weder PNG noch JPEG".into())
    }
}

/// One job's picture; `appdata` holds the programs' data folders.
pub fn decode(job: &Job, appdata: &Path) -> Result<Argb, String> {
    let bytes = match &job.source {
        Source::Bytes(b) => progwin::check::image_bytes(&job.id, b)?,
        Source::File(rel) => read_beneath(&appdata.join(&job.window), rel)?,
    };
    pixels(&bytes)
}

impl App {
    /// The decoding thread and its way back to the loop.
    pub fn pwin_images_start(&mut self, handle: &LoopHandle<'static, App>) {
        let (back, rx) = channel::channel::<Done>();
        if let Err(e) = handle.insert_source(rx, |ev, _, app: &mut App| {
            if let Ch::Msg(d) = ev {
                app.pwin_image_done(d);
            }
        }) {
            return crate::report::error("prog.images_unstarted", e.to_string());
        }
        let (tx, jobs) = mpsc::channel::<Job>();
        let root = PathBuf::from(APPDATA);
        let spawned = std::thread::Builder::new().name("bitscomp-progpics".into()).spawn(move || {
            while let Ok(job) = jobs.recv() {
                let result = decode(&job, &root);
                if back.send(Done { link: job.link, id: job.id, key: job.key, result }).is_err() {
                    return;
                }
            }
        });
        match spawned {
            Ok(_) => self.pwin.images.tx = Some(tx),
            Err(e) => crate::report::error("prog.images_unstarted", e),
        }
    }

    /// The pictures window `no`'s look names: new sources wait for the thread, those it no longer names are
    /// forgotten, and the first waiting one goes when the thread has none of this window's.
    pub(crate) fn pwin_images_ask(&mut self, no: u64) {
        let Some(l) = self.pwin.link_mut(no) else { return };
        let Some(look) = l.line.look() else { return };
        let mut want: HashMap<&str, u64> = HashMap::new();
        look.root.walk(&mut |n, _| {
            if let Node::Image { id, source, .. } = n {
                want.insert(id, key_of(source));
            }
        });
        l.win.pics.retain(|id, p| want.get(id.as_str()) == Some(&p.key()));
        for (id, key) in want {
            l.win.pics.entry(id.to_string()).or_insert(Pic::Waiting(key));
        }
        self.pwin_image_next(no);
    }

    /// The first picture of window `no`'s look that waits goes to the thread, unless the thread has one of this
    /// window's already.
    fn pwin_image_next(&mut self, no: u64) {
        let Some(l) = self.pwin.link_mut(no) else { return };
        if l.win.decoding.is_some() {
            return;
        }
        let Some(look) = l.line.look() else { return };
        // A look comes only after the hello (progwin::line), so a look has its window and its folder.
        let Some(window) = l.shown.as_ref().map(|s| s.window.clone()) else { return };
        let mut first = None;
        look.root.walk(&mut |n, _| {
            if let (None, Node::Image { id, source, .. }) = (&first, n)
                && let Some(Pic::Waiting(key)) = l.win.pics.get(id)
            {
                first = Some(Job { link: no, id: id.clone(), key: *key, source: source.clone(), window: window.clone() });
            }
        });
        let Some(job) = first else { return };
        l.win.decoding = Some(job.id.clone());
        let sent = match &self.pwin.images.tx {
            Some(tx) => tx.send(job).map_err(|e| (e.0, "the picture thread ended".to_string())),
            None => Err((job, "no picture thread".to_string())),
        };
        if let Err((job, why)) = sent {
            self.pwin_image_done(Done { link: job.link, id: job.id, key: job.key, result: Err(why) });
        }
    }

    /// A decoded picture (or why not), shown when the window still names that source; then the next waiting picture
    /// of the window goes to the thread.
    pub(crate) fn pwin_image_done(&mut self, d: Done) {
        let Some(l) = self.pwin.link_mut(d.link) else { return };
        if l.win.decoding.as_deref() == Some(d.id.as_str()) {
            l.win.decoding = None;
        }
        let link = d.link;
        if l.win.pics.get(&d.id).is_some_and(|p| matches!(p, Pic::Waiting(k) if *k == d.key)) {
            self.pwin_image_shown(d);
        }
        self.pwin_image_next(link);
    }

    /// `d`'s picture in its window, and a failure told to the program.
    fn pwin_image_shown(&mut self, d: Done) {
        let Some(l) = self.pwin.link_mut(d.link) else { return };
        let failed = d.result.as_ref().err().cloned();
        l.win.pics.insert(d.id.clone(), match d.result {
            Ok(a) => Pic::Ready(d.key, Arc::new(a)),
            Err(_) => Pic::Failed(d.key),
        });
        l.win.changed();
        self.needs_frame = true;
        if let Some(why) = failed {
            crate::report::warn("prog.image_failed", &format!("id={} why={}", d.id, svcevents::q(&why)));
            self.pwin_send(d.link, progwin::Event::ImageFailed { id: d.id, why });
        }
    }
}

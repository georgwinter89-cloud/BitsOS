//! The library index's thread and watches (split from library.rs, which keeps the sources and the scan): a scan
//! per request on a thread of its own (B4), inotify on the scan's folders asking for the next one, a timer where a
//! folder cannot be watched, and the main loop's swap of each new index.

use std::cell::RefCell;
use std::collections::HashSet;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, mpsc};

use smithay::reexports::calloop::channel::{self, Sender};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction};

use crate::library::{Icon, IconCache, Index, RESCAN, Roots, Source, decode_icons, scan};

const MASK: u32 = libc::IN_CREATE | libc::IN_ATTRIB | libc::IN_DELETE | libc::IN_MOVED_TO | libc::IN_MOVED_FROM
    | libc::IN_CLOSE_WRITE | libc::IN_DELETE_SELF | libc::IN_ONLYDIR;

struct Msg {
    /// None: the index did not change.
    index: Option<Arc<Index>>,
    /// The folders to watch, after every scan: the main loop watches each one it does not watch yet (a folder whose
    /// watch ended, or a root folder that came after the polling began, is watched again).
    dirs: Vec<PathBuf>,
}

/// The worker: a scan per request (requests queued meanwhile count once), the index first with its icons
/// pending, then again with them decoded; only a changed index is sent (the folders always are).
fn worker(roots: Roots, jobs: mpsc::Receiver<()>, tx: Sender<Msg>) {
    if let Err(e) = crate::spawn::background_class() {
        eprintln!("bitscomp: library: the scan thread keeps bitscomp's class (no Background: {e})");
    }
    let mut cache = IconCache::default();
    let mut last: Option<Index> = None;
    let exe = |p: &Path| crate::spawn::executable(p);
    while jobs.recv().is_ok() {
        while jobs.try_recv().is_ok() {}
        let mut s = scan(&roots, &exe);
        let mut decoded = s.index.clone();
        decode_icons(&mut decoded, &mut cache, &mut s.notes);
        cache.keep_used(&decoded);
        if last.as_ref() == Some(&decoded) {
            if tx.send(Msg { index: None, dirs: s.dirs }).is_err() {
                return;
            }
            continue;
        }
        let counts = |src: fn(&Source) -> bool| decoded.entries.iter().filter(|e| src(&e.source)).count();
        eprintln!(
            "bitscomp: library: {} programs (built-in {}, stick {}, packages {}, Steam games {}, Windows programs {}){}",
            decoded.entries.len(),
            counts(|s| *s == Source::Builtin),
            counts(|s| *s == Source::Stick),
            counts(|s| matches!(s, Source::Package(_))),
            counts(|s| matches!(s, Source::Steam(_))),
            counts(|s| *s == Source::Wine),
            if last.is_none() { "" } else { " after a change" }
        );
        for n in &s.notes {
            eprintln!("bitscomp: library: {n}");
        }
        let pending = s.index.entries.iter().any(|e| matches!(e.icon, Icon::Pending(_)));
        if last.is_none() && pending && tx.send(Msg { index: Some(Arc::new(s.index)), dirs: s.dirs.clone() }).is_err() {
            return;
        }
        if tx.send(Msg { index: Some(Arc::new(decoded.clone())), dirs: s.dirs }).is_err() {
            return;
        }
        last = Some(decoded);
    }
}

/// Starts the index: the worker thread, the watches on its folders, and `apply` with every new index on the main
/// loop (the swap). Generic over the loop's data so the host test runs it without a compositor.
pub fn start<D: 'static>(handle: &LoopHandle<'static, D>, roots: Roots, apply: impl Fn(&mut D, Arc<Index>) + 'static) -> Result<(), String> {
    let (tx, rx) = channel::channel::<Msg>();
    let (jtx, jrx) = mpsc::channel::<()>();
    let r = roots.clone();
    std::thread::Builder::new().name("bitscomp-library".into()).spawn(move || worker(r, jrx, tx)).map_err(|e| format!("library thread: {e}"))?;
    let watched: Rc<RefCell<HashSet<PathBuf>>> = Rc::default();
    let polling = Rc::new(std::cell::Cell::new(false));
    let (h, j) = (handle.clone(), jtx.clone());
    handle
        .insert_source(rx, move |ev, _, data| {
            let channel::Event::Msg(m) = ev else { return };
            if let Some(ix) = m.index {
                apply(data, ix);
            }
            for d in m.dirs {
                if !watched.borrow().contains(&d) {
                    watch_dir(&h, &d, &j, &watched, &polling, &roots);
                }
            }
        })
        .map_err(|e| format!("library channel: {e}"))?;
    jtx.send(()).map_err(|_| "library thread ended".to_string())
}

fn watch_dir<D: 'static>(h: &LoopHandle<'static, D>, d: &Path, jobs: &mpsc::Sender<()>, watched: &Rc<RefCell<HashSet<PathBuf>>>, polling: &Rc<std::cell::Cell<bool>>, roots: &Roots) {
    let root = *d == roots.apps || *d == roots.bin;
    match crate::backend::hotplug::inotify(&d.to_string_lossy(), MASK) {
        Ok(file) => {
            let fd = file.as_raw_fd();
            let (j, w, dd) = (jobs.clone(), watched.clone(), d.to_path_buf());
            let r = h.insert_source(Generic::new(file, Interest::READ, Mode::Level), move |_, _, _| {
                let gone = crate::backend::hotplug::drain(fd);
                // The scan thread ends only when the main loop is gone.
                crate::report::receiver_may_be_gone(j.send(()));
                if gone {
                    w.borrow_mut().remove(&dd);
                    return Ok(PostAction::Remove);
                }
                Ok(PostAction::Continue)
            });
            match r {
                Ok(_) => {
                    watched.borrow_mut().insert(d.to_path_buf());
                    // Once more now the watch is in place: a change since the scan is not missed.
                    crate::report::receiver_may_be_gone(jobs.send(()));
                }
                Err(e) => eprintln!("bitscomp: library: no watch on {}: {e}", d.display()),
            }
        }
        // A missing folder is no error (no /apps before PK-0); its parent's watch or the rescan sees it come.
        Err(e) => {
            if root || e.raw_os_error() != Some(libc::ENOENT) {
                if !polling.replace(true) {
                    eprintln!("bitscomp: library: no watch on {} ({e}); looking every {} s instead", d.display(), RESCAN.as_secs());
                    let j = jobs.clone();
                    let r = h.insert_source(Timer::from_duration(RESCAN), move |_, _, _| {
                        if j.send(()).is_err() { TimeoutAction::Drop } else { TimeoutAction::ToDuration(RESCAN) }
                    });
                    if let Err(e) = r {
                        eprintln!("bitscomp: library: no rescan timer either: {e}");
                    }
                }
            }
        }
    }
}

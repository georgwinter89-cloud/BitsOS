//! A file operation as a job on a thread of its own (never the view's): its progress (items and bytes done of
//! the total), pause, resume and cancel, and the question a conflict asks, answered by the person through the view.
//! The view learns of every change through `notify` (its event loop's wake-up) and reads the state then.

use crate::entry::Kind as EntryKind;
use crate::error::Error;
use crate::fsinfo::Mounts;
use crate::name::Name;
use crate::ops::{self, Op};
use crate::trash::Trashed;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::SystemTime;

pub type Notify = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Walking the sources: the totals grow.
    #[default]
    Counting,
    Working,
    Paused,
    /// Waiting for the answer to `Job::question`.
    Asking,
    Ended,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub items_done: u64,
    pub items_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub phase: Phase,
    /// What is being worked on.
    pub current: Option<PathBuf>,
    /// Names that meet on a target that ignores case, found before the first byte is written.
    pub meetings: Vec<Meeting>,
}

/// Names that differ only in case and meet in one target folder of a file system that ignores case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meeting {
    pub dir: PathBuf,
    pub names: Vec<Name>,
    pub fstype: String,
}

/// One side of a conflict, for "compare": name, size and date.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Side {
    pub path: PathBuf,
    pub name: Name,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: SystemTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The target folder has this name already.
    Exists,
    /// The target's file system ignores case: the names differ only in case and meet there.
    Meets { fstype: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub source: Side,
    pub target: Side,
    pub why: Why,
    /// Whether "replace" can keep the old one: Err when its volume has no Papierkorb (then the job stops at this
    /// conflict instead of destroying it).
    pub replace: Result<(), Error>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The old one goes to the Papierkorb, the new one takes its name.
    Replace,
    Skip,
    Cancel,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// What the job made (copies, moved names, a new folder, a renamed name).
    pub made: Vec<PathBuf>,
    /// Sources not copied or moved because the person chose "skip".
    pub skipped: Vec<PathBuf>,
    /// What the job could not take along, each with its reason (a pipe, a link onto FAT, a name FAT refuses).
    pub left_out: Vec<Error>,
    pub trashed: Vec<Trashed>,
    /// A delete's names on a file system that keeps no Papierkorb: nothing happened to them; the view asks
    /// "Endgültig löschen?" for them (Op::DeleteForever).
    pub forever: Vec<PathBuf>,
    /// What a delete for good removed.
    pub destroyed: Vec<PathBuf>,
    /// A temporary file of the job that could not be removed after a stop (its own, never another's).
    pub leftover: Vec<(PathBuf, Error)>,
    pub size: Option<Size>,
}

/// A folder's size, counted without following links.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub bytes: u64,
    pub files: u64,
    pub folders: u64,
    /// Folders that could not be read (their contents are not counted).
    pub unreadable: Vec<Error>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    Cancelled,
    Failed(Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub end: End,
    pub report: Report,
}

/// Why a job's work stops before its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Halt {
    Cancel,
    Fail(Error),
}

impl From<Error> for Halt {
    fn from(e: Error) -> Halt {
        Halt::Fail(e)
    }
}

#[derive(Default)]
struct State {
    progress: Progress,
    paused: bool,
    cancelled: bool,
    question: Option<Conflict>,
    answer: Option<(Choice, bool)>,
}

struct Shared {
    state: Mutex<State>,
    cv: Condvar,
    notify: Notify,
}

impl Shared {
    /// The state; a worker that panicked while holding it left nothing the others must not see (plain numbers).
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub struct Job {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<Outcome>>,
}

impl Job {
    /// Starts `op` on its own thread; `mounts` is the mount table it decides by (read once, `Mounts::read`).
    pub fn start(op: Op, mounts: Mounts, notify: Notify) -> std::io::Result<Job> {
        let shared = Arc::new(Shared { state: Mutex::new(State::default()), cv: Condvar::new(), notify });
        let ctl = Ctl { shared: shared.clone(), standing: None };
        let worker = std::thread::Builder::new().name("bitsfiles-job".into()).spawn(move || run(op, mounts, ctl))?;
        Ok(Job { shared, worker: Some(worker) })
    }

    pub fn progress(&self) -> Progress {
        self.shared.lock().progress.clone()
    }

    pub fn question(&self) -> Option<Conflict> {
        self.shared.lock().question.clone()
    }

    /// The answer to the open question; `for_all`: the same for every further conflict of this job.
    pub fn answer(&self, choice: Choice, for_all: bool) {
        let mut s = self.shared.lock();
        if s.question.is_some() {
            s.answer = Some((choice, for_all));
            self.shared.cv.notify_all();
        }
    }

    pub fn pause(&self) {
        self.set(|s| s.paused = true);
    }

    pub fn resume(&self) {
        self.set(|s| s.paused = false);
    }

    /// Stops the job at the next step; a copy in flight removes its own temporary file.
    pub fn cancel(&self) {
        self.set(|s| s.cancelled = true);
    }

    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Waits for the end.
    pub fn wait(mut self) -> Outcome {
        let w = self.worker.take();
        match w.map(JoinHandle::join) {
            Some(Ok(o)) => o,
            Some(Err(_)) | None => Outcome { end: End::Failed(Error { kind: crate::Kind::Crashed, path: None }), report: Report::default() },
        }
    }

    fn set(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.shared.lock());
        self.shared.cv.notify_all();
        (self.shared.notify)();
    }
}

impl Drop for Job {
    /// A job dropped before its end is cancelled and waited for, so no thread outlives the view's handle.
    fn drop(&mut self) {
        if let Some(w) = self.worker.take() {
            self.set(|s| s.cancelled = true);
            if w.join().is_err() {
                eprintln!("bitsfiles: event=job.panicked");
            }
        }
    }
}

fn run(op: Op, mounts: Mounts, mut ctl: Ctl) -> Outcome {
    let mut report = Report::default();
    let end = match ops::run(op, &mounts, &mut ctl, &mut report) {
        Ok(()) => End::Done,
        Err(Halt::Cancel) => End::Cancelled,
        Err(Halt::Fail(e)) => End::Failed(e),
    };
    ctl.update(|p| {
        p.phase = Phase::Ended;
        p.current = None;
    });
    Outcome { end, report }
}

/// The worker's side of a job.
pub struct Ctl {
    shared: Arc<Shared>,
    /// "The same for all further conflicts".
    standing: Option<Choice>,
}

impl Ctl {
    /// Between two steps: waits while paused, stops when cancelled. The view is told with no lock held (its
    /// wake-up may read the progress at once).
    pub fn go(&self) -> Result<(), Halt> {
        let mut s = self.shared.lock();
        loop {
            if s.cancelled {
                return Err(Halt::Cancel);
            }
            let phase = s.progress.phase;
            if !s.paused {
                if phase == Phase::Paused {
                    s.progress.phase = Phase::Working;
                    drop(s);
                    (self.shared.notify)();
                }
                return Ok(());
            }
            if phase != Phase::Paused {
                s.progress.phase = Phase::Paused;
                drop(s);
                (self.shared.notify)();
                s = self.shared.lock();
                continue;
            }
            s = self.shared.cv.wait(s).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// The person's choice for `c` (or the standing one); Cancel stops the job.
    pub fn ask(&mut self, c: Conflict) -> Result<Choice, Halt> {
        if let Some(choice) = self.standing {
            return if choice == Choice::Cancel { Err(Halt::Cancel) } else { Ok(choice) };
        }
        {
            let mut s = self.shared.lock();
            s.question = Some(c);
            s.answer = None;
            s.progress.phase = Phase::Asking;
        }
        (self.shared.notify)();
        let mut s = self.shared.lock();
        let (choice, all) = loop {
            if s.cancelled {
                s.question = None;
                return Err(Halt::Cancel);
            }
            if let Some(a) = s.answer.take() {
                break a;
            }
            s = self.shared.cv.wait(s).unwrap_or_else(std::sync::PoisonError::into_inner);
        };
        s.question = None;
        s.progress.phase = Phase::Working;
        drop(s);
        (self.shared.notify)();
        if all {
            self.standing = Some(choice);
        }
        if choice == Choice::Cancel {
            return Err(Halt::Cancel);
        }
        Ok(choice)
    }

    pub fn update(&self, f: impl FnOnce(&mut Progress)) {
        f(&mut self.shared.lock().progress);
        (self.shared.notify)();
    }
}

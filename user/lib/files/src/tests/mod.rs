//! Host tests of the file view's engine on real folders (run as the person, never as root: build rule 11), one
//! file per concern.

mod errors;
mod fat;
mod forever;
mod jobs;
mod kopie;
mod listing;
mod moves;
mod names;
mod open;
mod places;
mod step;
mod watch;

pub(crate) use step::stepped;

use crate::{End, Job, Mounts, Notify, Op, Outcome, Progress};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A fresh folder for one test below the build's target folder (a disk file system: ext4 on this host).
pub(crate) fn disk(name: &str) -> PathBuf {
    let target = option_env!("CARGO_TARGET_DIR").map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target"), PathBuf::from);
    fresh(&target.join("bitsfiles-tests").join(format!("{name}-{}", std::process::id())))
}

/// A fresh folder for one test in the system's temp folder (another file system than `disk` where /tmp is tmpfs).
pub(crate) fn temp(name: &str) -> PathBuf {
    fresh(&std::env::temp_dir().join(format!("bitsfiles-{}-{name}", std::process::id())))
}

fn fresh(d: &Path) -> PathBuf {
    if d.exists() {
        // A folder left read-only by a failed earlier run.
        let _ = std::process::Command::new("chmod").args(["-R", "u+rwx"]).arg(d).status();
        std::fs::remove_dir_all(d).unwrap();
    }
    std::fs::create_dir_all(d).unwrap();
    std::fs::canonicalize(d).unwrap()
}

pub(crate) fn put(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A mount table that names each folder with its file system type (the root `/` as ext4 under them).
pub(crate) fn mounts(list: &[(&Path, &str)]) -> Mounts {
    let mut t = String::from("1 0 8:1 / / rw - ext4 /dev/sda1 rw\n");
    for (i, (p, fs)) in list.iter().enumerate() {
        t.push_str(&format!("{} 1 0:{} / {} rw - {fs} none rw\n", i + 2, i + 50, p.display()));
    }
    Mounts::parse(t.as_bytes()).unwrap()
}

pub(crate) fn quiet() -> Notify {
    Arc::new(|| {})
}

/// Runs `op` to its end with no questions.
pub(crate) fn run(op: Op, m: Mounts) -> Outcome {
    Job::start(op, m, quiet()).unwrap().wait()
}

pub(crate) fn done(o: &Outcome) {
    assert_eq!(o.end, End::Done, "{:?}", o.report);
}

/// Waits (bounded) until `f` holds for the job; the bound is only a guard against a hang, never the expectation.
pub(crate) fn until(job: &Job, what: &str, f: impl Fn(&Job) -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !f(job) {
        assert!(Instant::now() < end, "never: {what} ({:?})", job.progress());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The names in `dir`, sorted.
pub(crate) fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

pub(crate) fn no_part_files(dir: &Path) {
    let parts: Vec<String> = names(dir).into_iter().filter(|n| n.starts_with(".bitsfiles-") && n.ends_with(".part")).collect();
    assert!(parts.is_empty(), "temporary files left in {}: {parts:?}", dir.display());
}

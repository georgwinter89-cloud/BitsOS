//! Lines into the kernel log (`/dev/kmsg`), which become events that bitsjournal keeps: every decision, every
//! grant change, the confirmer coming and going. A kmsg line is cut at about 240 bytes: lines stay short and
//! carry no argument values (secrets stay out of the journal, R8i). Without /dev/kmsg: stderr.

use std::sync::{Mutex, OnceLock};

static LOG: OnceLock<svcevents::Lines> = OnceLock::new();

fn lines() -> &'static svcevents::Lines {
    LOG.get_or_init(|| svcevents::Lines::new("bitsinstall"))
}

pub fn open() -> bool {
    lines().open()
}

/// PM-3: permd asks through these parts; its lines carry its own name. False: a line was written before (the
/// name stays bitsinstall's) or the kernel log cannot be opened.
pub fn open_as(who: &'static str) -> bool {
    LOG.set(svcevents::Lines::new(who)).is_ok() && lines().open()
}

pub fn info(msg: &str) {
    lines().info(msg);
}

pub fn warn(msg: &str) {
    lines().warn(msg);
}

/// Problems of a check that runs again and again over the same state (the paired-clients rescan, per request
/// with an unknown key): each is said when it first shows, not on every pass; one that went away is forgotten,
/// so it is said again when it comes back. A pass without problems after one without costs one atomic load.
pub struct Repeats {
    said: Mutex<Vec<String>>,
    any: std::sync::atomic::AtomicBool,
}

impl Repeats {
    pub const fn new() -> Repeats {
        Repeats { said: Mutex::new(Vec::new()), any: std::sync::atomic::AtomicBool::new(false) }
    }

    /// This pass's problems; the ones the last pass did not have are returned, to be said.
    pub fn fresh(&self, now: Vec<String>) -> Vec<String> {
        use std::sync::atomic::Ordering;
        if now.is_empty() && !self.any.load(Ordering::Acquire) {
            return now;
        }
        let mut said = self.said.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let new: Vec<String> = now.iter().filter(|m| !said.contains(m)).cloned().collect();
        self.any.store(!now.is_empty(), Ordering::Release);
        *said = now;
        new
    }

    /// `fresh`, each new problem said as a warning.
    pub fn warn(&self, now: Vec<String>) {
        for m in self.fresh(now) {
            warn(&m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Repeats;

    #[test]
    fn a_problem_is_said_once_until_it_goes_away() {
        let r = Repeats::new();
        assert_eq!(r.fresh(vec!["a: EIO".into()]), ["a: EIO"]);
        assert!(r.fresh(vec!["a: EIO".into()]).is_empty());
        assert_eq!(r.fresh(vec!["a: EIO".into(), "b: EACCES".into()]), ["b: EACCES"]);
        assert!(r.fresh(Vec::new()).is_empty());
        assert_eq!(r.fresh(vec!["a: EIO".into()]), ["a: EIO"]);
    }
}

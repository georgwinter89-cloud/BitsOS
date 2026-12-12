//! The round's look at init's ended children: who they were (a service with its back-off, the console shell, an
//! orphan) and the log line for each. W67-4: they are collected the moment they end by `initlib::harvest`'s thread;
//! the round only takes what it collected. Out of main.rs so main.rs stays below its size.

use std::time::{Duration, Instant};

use initlib::harvest::{self, Harvest};

use crate::{Init, Shell};
use initlib::Backoff;

impl Init {
    /// The thread that collects ended children, started by the first round: by then the power waker has set init's
    /// signal mask, which the thread inherits. One that cannot start is said, and the round then collects them itself
    /// as init always did, and tries again next round.
    fn harvest_start(&mut self) {
        match Harvest::start() {
            Ok(h) => {
                self.dedup.clear("harvest");
                self.harvest = Some(h);
            }
            Err(e) => self.log_repeat("harvest", &format!("no thread to collect ended children ({e}); the round collects them")),
        }
    }

    /// Init may have new children (the round started programs): the collecting thread waits for them again.
    pub(crate) fn harvest_wake(&self) {
        if let Some(h) = &self.harvest {
            h.wake();
        }
    }

    pub(crate) fn reap(&mut self) {
        if self.harvest.is_none() {
            self.harvest_start();
        }
        let (mut ended, thread_failed) = match &self.harvest {
            Some(h) => h.take(),
            None => (Vec::new(), None),
        };
        if let Some((f, times)) = thread_failed {
            self.log_repeat("harvest-wait", &format!("the collecting thread's {f}, {times} times since the last round; the round collects"));
        }
        // No thread, or one whose wait failed and that sleeps until this round's end: the round collects itself.
        if self.harvest.is_none() || thread_failed.is_some() {
            let (more, failed) = harvest::collect_ended();
            ended.extend(more);
            if let Some(f) = failed {
                self.log_repeat("wait4", &f.to_string());
            }
        }
        for (pid, st) in ended {
            self.ended(pid, st);
        }
    }

    fn ended(&mut self, pid: usize, st: i32) {
        self.reaped += 1;
        if self.register_ended(pid, st) {
            return;
        }
        let what = usys::status_text(st);
        let line = service_ended(&mut self.bitssnap, &mut self.bitssnap_backoff, &mut self.bitssnap_next, "bitssnap", pid, &what)
            .or_else(|| service_ended(&mut self.bitsinstall, &mut self.bitsinstall_backoff, &mut self.bitsinstall_next, "bitsinstall", pid, &what))
            .or_else(|| service_ended(&mut self.bitsmcp, &mut self.bitsmcp_backoff, &mut self.bitsmcp_next, "bitsmcp", pid, &what))
            .or_else(|| self.bitspkgd.ended(pid, &what))
            .or_else(|| self.bitseject.ended(pid, &what))
            .or_else(|| self.permd.ended(pid, &what))
            .or_else(|| self.ctxd.ended(pid, &what))
            .or_else(|| self.wine_prep.ended(pid, &what))
            .or_else(|| self.atspid.ended(pid, &what))
            .or_else(|| self.portald.ended(pid, &what))
            .or_else(|| self.fritzd.ended(pid, &what))
            .or_else(|| self.access.ended(pid, &what))
            .or_else(|| service_ended(&mut self.bitsjournal, &mut self.bitsjournal_backoff, &mut self.bitsjournal_next, "bitsjournal", pid, &what))
            .or_else(|| service_ended(&mut self.settingsd, &mut self.settingsd_backoff, &mut self.settingsd_next, "settingsd", pid, &what));
        if let Some(line) = line {
            self.log(&line);
            return;
        }
        if self.first_ended(pid, &what) {
            return;
        }
        match self.shell.take() {
            Some(sh) if sh.pid == pid => self.shell_ended(sh, &what),
            other => {
                self.shell = other;
                self.log(&format!("reaped pid {pid} ({what})"));
            }
        }
    }
}

/// A service restarted with its own back-off ended if `pid` was its: the slot is cleared, the next start set, and the
/// line to say returned.
fn service_ended(slot: &mut Option<Shell>, backoff: &mut Backoff, next: &mut Instant, name: &str, pid: usize, what: &str) -> Option<String> {
    let sh = slot.take_if(|sh| sh.pid == pid)?;
    let ran = sh.started.elapsed();
    let delay = backoff.next(ran.as_millis() as u64);
    *next = Instant::now() + Duration::from_millis(delay);
    Some(format!("{name} (pid {pid}) ended: {what} after {} s; next start in {} s", ran.as_secs(), delay / 1000))
}

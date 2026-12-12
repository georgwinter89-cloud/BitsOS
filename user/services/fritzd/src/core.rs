//! fritzd's one state (plan/spec/tv-block.md 4.2, 4.3): the settings, the grant and the pin (both also in
//! fritz.state), the link to the box, and what the bar is shown. Every change of the TV's access is read back
//! from the box; the bar shows what the box says. Time comes in as an argument (`Now`), so the loop and the
//! tests pass it the same way.

use crate::actions::Fritz;
use crate::error::{BoxError, hex};
use crate::grant::{Grant, Saved, Store};
use crate::proto::{State, Tv};
use crate::tr64::{Link, Login};
use crate::xml::Host;
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use svcevents::{Events, Level, q};

/// The poll of the box's truth: so a change made in the box itself reaches the bar.
pub const POLL: Duration = Duration::from_secs(60);
/// The poll for `FAST_FOR` after a command (the box's own page or app may follow up), and for `LOOK_FOR` after the
/// bar's `looking`.
pub const POLL_FAST: Duration = Duration::from_secs(5);
pub const FAST_FOR: Duration = Duration::from_secs(60);
/// The fast poll after the bar's `looking`: two of its 5 s reminders, so one that comes late keeps it; a bar that
/// stops sending them falls back to `POLL` by itself.
pub const LOOK_FOR: Duration = Duration::from_secs(10);
/// A block that failed when a free time ended is tried again this often.
pub const RETRY: Duration = Duration::from_secs(30);

/// Wall clock (Unix seconds, for grants) and monotonic time (for polls and retries).
#[derive(Clone, Copy, Debug)]
pub struct Now {
    pub wall: i64,
    pub mono: Instant,
}

impl Now {
    pub fn real() -> Now {
        let wall = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        Now { wall, mono: Instant::now() }
    }
}

/// The settings fritzd works with: the login (None while `fritz.user` is empty: no contact at all, R9) and the
/// TV's MAC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub login: Option<Login>,
    pub tv: Option<String>,
    /// Why the settings could not be read, if so.
    pub problem: Option<String>,
}

pub type Locate = Box<dyn Fn() -> Result<SocketAddr, BoxError> + Send>;

pub struct Core {
    ev: Events,
    locate: Locate,
    store: Result<Store, String>,
    saved: Saved,
    cfg: Config,
    link: Option<(SocketAddr, Link)>,
    state: State,
    /// A timed grant ended (or was found at start) and the TV is not blocked yet.
    block_due: bool,
    retry_at: Option<Instant>,
    next_poll: Instant,
    fast_until: Instant,
    /// The last time the box's truth was asked for (a poll or a change's read-back).
    read_at: Instant,
}

const NOT_SET_UP: &str = "Die Fernseher-Sperre ist nicht eingerichtet (Einstellungen › Heimnetz › Fernseher-Sperre)";

impl Core {
    /// fritzd's start: fritz.state from `store`, a timed grant in it ended (the TV blocked, whatever the clock
    /// says), then the box asked.
    pub fn start(ev: Events, store: Result<Store, String>, locate: Locate, cfg: Config, now: Now) -> Core {
        let mut c = Core {
            ev,
            locate,
            store,
            saved: Saved::default(),
            cfg,
            link: None,
            state: State::default(),
            block_due: false,
            retry_at: None,
            next_poll: now.mono,
            fast_until: now.mono,
            read_at: now.mono,
        };
        match c.store.as_ref().map_err(String::clone).and_then(Store::load) {
            Ok(s) => c.saved = s,
            Err(e) => {
                // A grant that cannot be read may have been a timed one: blocked to be safe.
                c.ev.emit(Level::Error, "state.unreadable", &format!("error={}; the TV is blocked", q(&e)));
                c.block_due = true;
            }
        }
        if let Some(Grant::Until { until, .. }) = c.saved.grant {
            c.ev.emit(Level::Info, "grant.ended_at_start", &format!("until={until}"));
            c.block_due = true;
        }
        c.tick(now);
        c
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn set_up(&self) -> bool {
        self.cfg.login.is_some() && self.cfg.tv.is_some()
    }

    /// New settings: a new login starts a new link (its digest challenge was the old user's). Another TV while a
    /// timed free time runs ends that free time with the TV chosen before blocked, so no device is left free that
    /// the bar no longer shows and no later block reaches. True when the settings differ from those before.
    pub fn set_config(&mut self, cfg: Config, now: Now) -> bool {
        if cfg == self.cfg {
            return false;
        }
        if cfg.tv != self.cfg.tv && matches!(self.saved.grant, Some(Grant::Until { .. })) {
            self.end_old_tvs_grant(now);
        }
        if cfg.login != self.cfg.login {
            self.link = None;
        }
        self.cfg = cfg;
        self.state = State { set_up: self.set_up(), ..State::default() };
        self.next_poll = now.mono;
        self.tick(now);
        true
    }

    /// How long the loop may sleep: until the next poll or retry. While a timed grant runs, at most a second: its
    /// end is wall time, which the monotonic clock cannot foresee (the wall clock may jump). Once it is over and
    /// its block is due, the grant stays saved until the block worked, but only the retry's time counts.
    pub fn wait(&self, now: Now) -> Duration {
        let due = self.retry_at.filter(|_| self.block_due).map_or(self.next_poll, |r| r.min(self.next_poll));
        let d = due.saturating_duration_since(now.mono);
        let running = !self.block_due && self.saved.grant.and_then(|g| g.until()).is_some();
        if running { d.min(Duration::from_secs(1)) } else { d }
    }

    /// The timers: a free time that ended is blocked, a failed block retried, the box polled.
    pub fn tick(&mut self, now: Now) {
        if self.saved.grant.is_some_and(|g| g.over(now.wall)) && !self.block_due {
            self.ev.emit(
                Level::Info,
                "grant.over",
                &format!("until={}", self.saved.grant.and_then(|g| g.until()).unwrap_or(0)),
            );
            self.block_due = true;
            self.retry_at = None;
            self.state.until = None;
        }
        if self.block_due && self.retry_at.is_none_or(|r| now.mono >= r) {
            self.end_grant(now);
        } else if now.mono >= self.next_poll {
            self.refresh(now);
        }
    }

    /// The block that ends a timed grant; on failure the error state and a retry in `RETRY`.
    fn end_grant(&mut self, now: Now) {
        if !self.set_up() {
            self.state = State { set_up: false, ..State::default() };
            self.retry_at = Some(now.mono + RETRY);
            return;
        }
        match self.set_blocked(true, now) {
            Ok(()) => {
                self.block_due = false;
                self.retry_at = None;
                self.saved.grant = None;
                match self.save() {
                    Ok(()) => self.ev.emit(Level::Info, "grant.blocked", ""),
                    Err(e) => self.ev.emit(
                        Level::Error,
                        "state.unsaved",
                        &format!("error={}; the next start blocks again", q(&e)),
                    ),
                }
            }
            Err(e) => {
                self.ev.emit_once(Level::Warn, "grant.block_failed", &format!("error={}", q(&e)));
                self.retry_at = Some(now.mono + RETRY);
            }
        }
    }

    /// With the settings still the old ones: the old TV blocked, the grant ended either way (it was that TV's).
    fn end_old_tvs_grant(&mut self, now: Now) {
        match self.set_blocked(true, now) {
            Ok(()) => self.ev.emit(Level::Info, "grant.ended_by_tv_change", ""),
            Err(e) => self.ev.emit(
                Level::Error,
                "grant.old_tv_free",
                &format!("error={}; the TV chosen before stays free", q(&e)),
            ),
        }
        self.saved.grant = None;
        self.block_due = false;
        self.retry_at = None;
        if let Err(e) = self.save() {
            self.ev.emit(Level::Error, "state.unsaved", &format!("error={}; the next start blocks", q(&e)));
        }
    }

    /// One contact with the box: the link (made anew when the address changed), the pin kept when it was set.
    fn contact<T>(&mut self, f: impl FnOnce(&mut Fritz) -> Result<T, BoxError>) -> Result<T, BoxError> {
        let login = self.cfg.login.clone().ok_or_else(|| BoxError::NotHome(NOT_SET_UP.into()))?;
        let at = (self.locate)()?;
        let link = match &mut self.link {
            Some((a, l)) if *a == at => l,
            slot => &mut slot.insert((at, Link::new(at))).1,
        };
        let before = self.saved.pin;
        let mut pin = self.saved.pin;
        let r = f(&mut Fritz { link, login: &login, pin: &mut pin });
        if pin != before {
            self.saved.pin = pin;
            self.ev.emit(Level::Info, "cert.pinned", &format!("sha256={}", pin.as_ref().map_or_else(String::new, hex)));
            if let Err(e) = self.save() {
                self.ev.emit(Level::Error, "state.unsaved", &format!("error={}", q(&e)));
            }
        }
        r
    }

    fn save(&self) -> Result<(), String> {
        self.store.as_ref().map_err(String::clone)?.save(&self.saved)
    }

    /// The TV by its MAC, as the state names it, and its address.
    fn find_tv(f: &mut Fritz, mac: &str) -> Result<(Tv, String), BoxError> {
        let h = f.tv(mac)?;
        let ip = h.ip.clone().ok_or(BoxError::NoAddress)?;
        Ok((Tv { name: h.name, mac: h.mac, ip: h.ip, online: h.online }, ip))
    }

    /// Blocks or frees the TV and reads it back; the state follows the read value.
    fn set_blocked(&mut self, block: bool, now: Now) -> Result<(), String> {
        let mac = self.cfg.tv.clone().ok_or(NOT_SET_UP)?;
        let r = self.contact(|f| {
            let (tv, ip) = Self::find_tv(f, &mac)?;
            f.set_blocked(&ip, block)?;
            Ok(tv)
        });
        self.fast_until = now.mono + FAST_FOR;
        self.next_poll = now.mono + POLL_FAST;
        self.read_at = now.mono;
        match r {
            Ok(tv) => {
                self.state.tv = Some(tv);
                self.state.blocked = Some(block);
                self.state.error = None;
                self.state.until = if block { None } else { self.saved.grant.and_then(|g| g.until()) };
                Ok(())
            }
            Err(e) => Err(self.failed(e)),
        }
    }

    /// The error state: the text for the bar; the last confirmed state stays.
    fn failed(&mut self, e: BoxError) -> String {
        let t = e.text();
        self.state.error = Some(t.clone());
        t
    }

    /// The box's truth for the bar. A box that says "blocked" while a grant runs ends the grant: Georg blocked in
    /// the box's own page or app.
    fn refresh(&mut self, now: Now) {
        let poll = if now.mono < self.fast_until { POLL_FAST } else { POLL };
        self.next_poll = now.mono + poll;
        self.read_at = now.mono;
        self.state.set_up = self.set_up();
        if !self.set_up() {
            self.state = State { set_up: false, error: self.cfg.problem.clone(), ..State::default() };
            return;
        }
        let Some(mac) = self.cfg.tv.clone() else { return };
        let r = self.contact(|f| {
            let (tv, ip) = Self::find_tv(f, &mac)?;
            Ok((tv, f.blocked(&ip)?))
        });
        match r {
            Ok((tv, blocked)) => {
                if blocked && self.saved.grant.is_some() && !self.block_due {
                    self.ev.emit(Level::Info, "grant.ended_by_box", "");
                    self.saved.grant = None;
                    if let Err(e) = self.save() {
                        self.ev.emit(Level::Error, "state.unsaved", &format!("error={}", q(&e)));
                    }
                }
                self.state.tv = Some(tv);
                self.state.blocked = Some(blocked);
                self.state.until =
                    if blocked || self.block_due { None } else { self.saved.grant.and_then(|g| g.until()) };
                self.state.error = if self.block_due { self.state.error.clone() } else { None };
            }
            Err(e) => {
                let t = self.failed(e);
                self.ev.emit_once(Level::Warn, "poll.failed", &format!("error={}", q(&t)));
            }
        }
    }

    /// The bar's list is open (spec 4.3): the box polled every `POLL_FAST` for `LOOK_FOR`, at once when the last
    /// read is older than that. No box call of its own: the poll makes it.
    pub fn looking(&mut self, now: Now) {
        self.fast_until = self.fast_until.max(now.mono + LOOK_FOR);
        self.next_poll = self.next_poll.min(self.read_at + POLL_FAST);
    }

    /// Georg's "block now".
    pub fn block(&mut self, now: Now) -> Result<(), String> {
        if !self.set_up() {
            return Err(NOT_SET_UP.into());
        }
        self.set_blocked(true, now)?;
        self.block_due = false;
        self.retry_at = None;
        if self.saved.grant.take().is_some() {
            self.save().map_err(|e| format!("Gesperrt, aber der Zustand ließ sich nicht speichern ({e})"))?;
        }
        self.ev.emit(Level::Info, "blocked", "");
        Ok(())
    }

    /// Georg's "free until" (None: until further notice). The grant is kept before the box is changed, so a crash
    /// in between still ends a timed one at the next start.
    pub fn free(&mut self, until: Option<i64>, now: Now) -> Result<(), String> {
        if !self.set_up() {
            return Err(NOT_SET_UP.into());
        }
        let g = Grant::new(until, now.wall)?;
        let old = self.saved.grant.replace(g);
        if let Err(e) = self.save() {
            self.saved.grant = old;
            return Err(format!("Der Zustand ließ sich nicht speichern ({e})"));
        }
        if let Err(e) = self.set_blocked(false, now) {
            self.saved.grant = old;
            if let Err(se) = self.save() {
                self.ev.emit(Level::Error, "state.unsaved", &format!("error={}", q(&se)));
            }
            return Err(e);
        }
        self.block_due = false;
        self.retry_at = None;
        self.ev.emit(
            Level::Info,
            "freed",
            &format!("until={}", until.map_or_else(|| "forever".into(), |u| u.to_string())),
        );
        Ok(())
    }

    /// The box's device list (needs only the login: the settings page lists it to choose the TV).
    pub fn devices(&mut self) -> Result<Vec<Host>, String> {
        self.contact(|f| f.hosts()).map_err(|e| e.text())
    }

    /// (model, FRITZ!OS, may change settings, the pinned certificate's hash).
    pub fn probe(&mut self) -> Result<(String, String, bool, String), String> {
        let (m, os, may) = self.contact(|f| f.probe()).map_err(|e| e.text())?;
        Ok((m, os, may, self.saved.pin.as_ref().map_or_else(String::new, hex)))
    }

    /// "Neu vertrauen": the pin forgotten, the next contact pins the box's certificate anew; its hash.
    pub fn trust(&mut self, now: Now) -> Result<String, String> {
        self.saved.pin = None;
        self.save().map_err(|e| format!("Der Zustand ließ sich nicht speichern ({e})"))?;
        self.ev.emit(Level::Info, "cert.forgotten", "");
        let r = self.contact(|f| f.probe());
        self.next_poll = now.mono;
        self.tick(now);
        r.map_err(|e| e.text())?;
        Ok(self.saved.pin.as_ref().map_or_else(String::new, hex))
    }

    /// SIGTERM (init's shutdown gives 5 s): a running timed grant ends with one block. If it fails, the grant
    /// stays in fritz.state and the next start blocks.
    pub fn shutdown(&mut self, now: Now) {
        if !matches!(self.saved.grant, Some(Grant::Until { .. })) {
            return;
        }
        match self.set_blocked(true, now) {
            Ok(()) => {
                self.saved.grant = None;
                match self.save() {
                    Ok(()) => self.ev.emit(Level::Info, "shutdown.blocked", ""),
                    Err(e) => self.ev.emit(
                        Level::Error,
                        "state.unsaved",
                        &format!("error={}; the next start blocks again", q(&e)),
                    ),
                }
            }
            Err(e) => {
                self.ev.emit(Level::Error, "shutdown.block_failed", &format!("error={}; the next start blocks", q(&e)))
            }
        }
    }
}

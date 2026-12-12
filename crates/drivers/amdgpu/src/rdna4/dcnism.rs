//! Wave 58 (DI): Linux 7.3.1's idle state manager for one CRTC (amdgpu_dm/amdgpu_dm_ism.c, new in 7.3), the part of
//! DC's idle optimisation that decides when the screen counts as static: the state machine (`dm_ism_next_state`
//! :42-124), the hysteresis from the history of the last idle periods (`dm_ism_get_idle_allow_delay` :156-216, the
//! history `dm_ism_insert_record` :255-268), the static-screen delay (`dm_ism_get_sso_delay` :127-148), and what
//! each transition commits (`dm_ism_dispatch_power_state` :363-421 with `dm_ism_commit_idle_optimization_state`
//! :296-333). Linux's delayed works are deadlines here (`hysteresis_at`, `sso_at`), its clock the caller's `now` in
//! nanoseconds; `default_ism_config` (amdgpu_dm_crtc.c:742-749) is `Config::LINUX`.
//!
//! Pure: no card, no lock. A commit is Linux's `(vblank_enabled, allow_panel_sso)`; with one CRTC Linux's
//! `active_vblank_irq_count` is 1 exactly while vblank is enabled, so a commit allows idle iff `!vblank_enabled`
//! (`Commit::allows`). The static-screen part (`amdgpu_dm_crtc_set_static_screen_optimze`) does nothing on an external
//! monitor (no PSR, no Replay, amdgpu_dm_psr.c:174, amdgpu_dm_replay.c:186), so `OPTIMIZED_IDLE_SSO` is one disallow
//! and one allow again, as Linux's `dc_allow_idle_optimizations` calls it.

/// `AMDGPU_DM_IDLE_HIST_LEN`.
pub const HIST_LEN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    FullPowerRunning,
    FullPowerBusy,
    HysteresisWaiting,
    HysteresisBusy,
    OptimizedIdle,
    OptimizedIdleSso,
    TimerAborted,
}

impl State {
    /// Linux's names (`dm_ism_states_str`), for the journal.
    pub fn name(self) -> &'static str {
        match self {
            State::FullPowerRunning => "FULL_POWER_RUNNING",
            State::FullPowerBusy => "FULL_POWER_BUSY",
            State::HysteresisWaiting => "HYSTERESIS_WAITING",
            State::HysteresisBusy => "HYSTERESIS_BUSY",
            State::OptimizedIdle => "OPTIMIZED_IDLE",
            State::OptimizedIdleSso => "OPTIMIZED_IDLE_SSO",
            State::TimerAborted => "TIMER_ABORTED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Immediate,
    EnterIdleRequested,
    ExitIdleRequested,
    BeginCursorUpdate,
    EndCursorUpdate,
    TimerElapsed,
    SsoTimerElapsed,
}

/// `struct amdgpu_dm_ism_config`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub filter_num_frames: u64,
    pub filter_history_size: usize,
    pub filter_entry_count: u32,
    pub activation_num_delay_frames: u64,
    pub filter_old_history_threshold: u64,
    pub sso_num_frames: u64,
}

impl Config {
    pub const LINUX: Config = Config { filter_num_frames: 4, filter_history_size: 8, filter_entry_count: 1, activation_num_delay_frames: 4, filter_old_history_threshold: 0, sso_num_frames: 11 };
}

/// `struct amdgpu_dm_ism_record`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Record {
    pub timestamp_ns: u64,
    pub duration_ns: u64,
}

/// One `dm_ism_commit_idle_optimization_state(vblank_enabled, allow_panel_sso)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Commit {
    pub vblank_enabled: bool,
    pub allow_panel_sso: bool,
}

impl Commit {
    /// `dc_allow_idle_optimizations(dc, false)` first.
    pub fn disallows(&self) -> bool {
        self.vblank_enabled || self.allow_panel_sso
    }
    /// `dc_allow_idle_optimizations(dc, true)` after (one CRTC: no other vblank requester).
    pub fn allows(&self) -> bool {
        !self.vblank_enabled
    }
}

/// The commits of one event, in order (at most two: an exit's, then none; an SSO's one).
pub type Commits = [Option<Commit>; 2];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ism {
    pub config: Config,
    pub state: State,
    pub previous: State,
    pub records: [Record; HIST_LEN],
    pub next_record: usize,
    pub last_idle_ns: u64,
    /// The stream's frame in ns (`v_total * h_total * 10^7 / pix_clk_100hz`).
    pub frame_ns: u64,
    /// `delayed_work` and `sso_delayed_work` while armed.
    pub hysteresis_at: Option<u64>,
    pub sso_at: Option<u64>,
}

fn next(s: State, e: Event) -> Option<State> {
    use Event::*;
    use State::*;
    Some(match (s, e) {
        (FullPowerRunning, EnterIdleRequested) => HysteresisWaiting,
        (FullPowerRunning, BeginCursorUpdate) => FullPowerBusy,
        (FullPowerBusy, EnterIdleRequested) => HysteresisBusy,
        (FullPowerBusy, EndCursorUpdate) => FullPowerRunning,
        (HysteresisWaiting, ExitIdleRequested) => TimerAborted,
        (HysteresisWaiting, BeginCursorUpdate) => HysteresisBusy,
        (HysteresisWaiting, TimerElapsed | Immediate) => OptimizedIdle,
        (HysteresisBusy, ExitIdleRequested) => FullPowerBusy,
        (HysteresisBusy, EndCursorUpdate) => HysteresisWaiting,
        (OptimizedIdle, ExitIdleRequested) => FullPowerRunning,
        (OptimizedIdle, BeginCursorUpdate) => HysteresisBusy,
        (OptimizedIdle, SsoTimerElapsed | Immediate) => OptimizedIdleSso,
        (OptimizedIdleSso, ExitIdleRequested) => FullPowerRunning,
        (OptimizedIdleSso, BeginCursorUpdate) => HysteresisBusy,
        (TimerAborted, Immediate) => FullPowerRunning,
        _ => return None,
    })
}

impl Ism {
    /// `amdgpu_dm_ism_init`: full power, the history zeroed (the CRTC's kzalloc).
    pub fn new(config: Config, frame_ns: u64) -> Ism {
        let s = State::FullPowerRunning;
        Ism { config, state: s, previous: s, records: [Record::default(); HIST_LEN], next_record: 0, last_idle_ns: 0, frame_ns, hysteresis_at: None, sso_at: None }
    }

    /// `dm_ism_get_sso_delay`.
    pub fn sso_delay(&self) -> u64 {
        self.config.sso_num_frames * self.frame_ns
    }

    /// `dm_ism_get_idle_allow_delay`: the activation delay if the newest records hold enough short idle periods.
    pub fn allow_delay(&self) -> u64 {
        let c = &self.config;
        if c.filter_num_frames == 0 || c.filter_entry_count == 0 || c.activation_num_delay_frames == 0 {
            return 0;
        }
        let short = c.filter_num_frames * self.frame_ns;
        let old = c.filter_old_history_threshold * self.frame_ns;
        let size = c.filter_history_size.max(c.filter_entry_count as usize).min(HIST_LEN);
        let (mut pos, mut count) = (self.next_record, 0u32);
        for _ in 0..size {
            if pos == 0 || pos > HIST_LEN {
                pos = HIST_LEN;
            }
            pos -= 1;
            if self.records[pos].duration_ns <= short {
                count += 1;
            }
            if count >= c.filter_entry_count {
                break;
            }
            if old > 0 && self.last_idle_ns.wrapping_sub(self.records[pos].timestamp_ns) > old {
                break;
            }
        }
        if count >= c.filter_entry_count { c.activation_num_delay_frames * self.frame_ns } else { 0 }
    }

    fn insert_record(&mut self, now: u64) {
        if self.next_record >= HIST_LEN {
            self.next_record = 0;
        }
        self.records[self.next_record] = Record { timestamp_ns: now, duration_ns: now.wrapping_sub(self.last_idle_ns) };
        self.next_record += 1;
    }

    /// `amdgpu_dm_ism_commit_event`: the event and every IMMEDIATE that follows from it, at `now`.
    pub fn event(&mut self, event: Event, now: u64) -> Commits {
        let mut out: Commits = [None, None];
        let mut n = 0;
        let mut e = Some(event);
        while let Some(ev) = e {
            e = None;
            if let Some(s) = next(self.state, ev) {
                (self.previous, self.state) = (self.state, s);
                e = self.dispatch(now, &mut |c| {
                    if n < out.len() {
                        out[n] = Some(c);
                        n += 1;
                    }
                });
            }
        }
        out
    }

    /// The deadline that passed at `now`, as its event (the hysteresis first, as only one is armed at a time).
    pub fn due(&self, now: u64) -> Option<Event> {
        if self.hysteresis_at.is_some_and(|t| now >= t) {
            return Some(Event::TimerElapsed);
        }
        self.sso_at.is_some_and(|t| now >= t).then_some(Event::SsoTimerElapsed)
    }

    /// The next armed deadline.
    pub fn deadline(&self) -> Option<u64> {
        match (self.hysteresis_at, self.sso_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// `dm_ism_dispatch_power_state`, then `dm_ism_dispatch_next_event`.
    fn dispatch(&mut self, now: u64, commit: &mut dyn FnMut(Commit)) -> Option<Event> {
        let exit = Commit { vblank_enabled: true, allow_panel_sso: false };
        match self.previous {
            // Linux cancels the work unless it is the work that ran (or the delay was 0): either way none is armed.
            State::HysteresisWaiting => self.hysteresis_at = None,
            State::OptimizedIdle if self.state != State::OptimizedIdleSso => {
                self.sso_at = None;
                self.insert_record(now);
                commit(exit);
            }
            State::OptimizedIdle => self.sso_at = None,
            State::OptimizedIdleSso => {
                self.insert_record(now);
                commit(exit);
            }
            _ => {}
        }
        let (mut delay, mut sso) = (0, 0);
        match self.state {
            State::HysteresisWaiting => {
                self.last_idle_ns = now;
                delay = self.allow_delay();
                if delay > 0 {
                    self.hysteresis_at = Some(now + delay);
                }
            }
            State::OptimizedIdle => {
                sso = self.sso_delay();
                if sso > 0 {
                    if self.config.sso_num_frames >= self.config.filter_num_frames {
                        commit(Commit { vblank_enabled: false, allow_panel_sso: false });
                    }
                    self.sso_at = Some(now + sso);
                }
            }
            State::OptimizedIdleSso => commit(Commit { vblank_enabled: false, allow_panel_sso: true }),
            State::TimerAborted => {
                self.insert_record(now);
                commit(exit);
            }
            _ => {}
        }
        match self.state {
            State::HysteresisWaiting if delay == 0 => Some(Event::Immediate),
            State::OptimizedIdle if sso == 0 => Some(Event::Immediate),
            State::TimerAborted => Some(Event::Immediate),
            _ => None,
        }
    }
}

//! The set runner's state, apart from the desktop it draws on: the installed sets and their verdicts, the chosen
//! set, the events under way and the one preview. The desktop tells it what happened (`start`, `end`, ...) and asks it
//! what to draw (`look`); it never changes the desktop's state, so no window, focus or key waits for it (spec §3).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use super::load::Set;
use super::{Event, Shape, clock};
use crate::theme::Motion;

/// A set's verdict.
#[derive(Debug)]
pub enum State {
    /// Read and checked; its programs are not compiled yet.
    Read(Rc<Set>),
    /// Compiled: it may be chosen.
    Ready(Rc<Set>),
    /// Not offered, with the reason (the manifest's, a file's or the compiler's first line).
    Refused(String),
}

impl State {
    /// Its verdict in one word (`ctl fx`).
    pub fn word(&self) -> &'static str {
        match self {
            State::Read(_) => "checking",
            State::Ready(_) => "ok",
            State::Refused(_) => "refused",
        }
    }
}

/// An installed set as the settings page lists it.
#[derive(Debug)]
pub struct Entry {
    pub id: String,
    /// Empty when the manifest could not be read.
    pub name_de: String,
    pub name_en: String,
    pub state: State,
}

/// Whose event a play is: a new event of the same owner cuts the running one at its current picture (no queue).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Window(u64),
    Switch,
    Focus,
    Notice,
    Boot,
    /// `ctl fx play`.
    Ctl,
}

/// The rectangles an event gets (output px, x y w h; `from` a point).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Inputs {
    pub rect: [f32; 4],
    pub to: [f32; 4],
    pub from: [f32; 2],
    pub prev: [f32; 4],
    /// How far the play this one cut had come (its `u_p` at the cut), 1 when it cut none (`u_prev_p`): a new event
    /// goes on from the running one's current picture (spec §3), e.g. focus's light on the window before.
    pub prev_p: f32,
}

/// Where a play is in its life.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// The one-shot part (a notice's way in).
    Run,
    /// At its end picture while it lasts (focus, a notice on the screen), with its `u_t` and `T` from the moment it
    /// came to stand under the tempo then (spec 7.3): a later tempo or set changes no picture that stands.
    Held { t: f32, time: f32 },
    /// The boot before its leave.
    Starting,
    /// The boot's leave.
    Leave,
    /// The notice's way out.
    Out,
}

struct Play {
    owner: Owner,
    set: Rc<Set>,
    prog: usize,
    serial: u64,
    began: Duration,
    /// The continuous `u_t` at `began` (the tempo changed while it played: its clock goes on from there).
    t0: f32,
    /// When its part began; for a play that stands, when it came to stand (its picture is the one of that moment).
    start: Duration,
    len: Duration,
    phase: Phase,
    at: Inputs,
    /// `ctl fx hold K`: stands at this progress.
    hold: Option<f32>,
}

/// What a play shows in this frame.
#[derive(Clone, Debug)]
pub struct Look {
    pub set: Rc<Set>,
    pub prog: usize,
    /// A new serial is a new old picture (`u_old`, a closed window's `u_win`).
    pub serial: u64,
    pub p: f32,
    pub t: f32,
    /// The continuous clock `T` of this picture.
    pub time: f32,
    pub at: Inputs,
    pub phase: Phase,
}

impl Look {
    /// It stands on the screen while it lasts and paces its own frames as continuous motion does (refresh, calm
    /// `CALM_STEP`, none at off): the boot still starting. Focus and a card that stand after their way in are a
    /// still picture (spec §2: idle-cheap): their `T` and `u_t` stand at the moment they came to stand, so their
    /// element stays the same and asks for no frame; a window that moves draws it again through its own change.
    pub fn paced(&self) -> bool {
        self.phase == Phase::Starting
    }
}

/// Why the chosen set plays no motion (said once per chosen id).
#[derive(Debug, PartialEq)]
pub enum Verdict {
    Missing(String),
    Refused { id: String, name: String, reason: String },
}

struct Preview {
    set: Rc<Set>,
    only: Option<usize>,
    start: Duration,
    serial: u64,
    drawn: bool,
    /// `ctl fx preview`'s card over everything (the page draws its own card instead).
    area: Option<[i32; 4]>,
    /// At Bewegung aus, how long the picture last drawn stands until the preview's next turn: the one frame asked
    /// for then (no motion between, but the loop steps on and a one-event preview ends on time).
    turn_left: Duration,
}

/// A preview's picture in its card.
#[derive(Clone, Debug)]
pub struct PreviewLook {
    pub set: Rc<Set>,
    pub prog: usize,
    pub serial: u64,
    pub p: f32,
    pub t: f32,
    pub progress: f32,
    pub leaving: bool,
}

/// A one-shot preview rests this long on its end picture.
const REST: Duration = Duration::from_millis(500);
/// A notice stands this long in a preview between its way in and out.
const NOTICE_HELD: Duration = Duration::from_millis(1200);
/// A continuous event's turn in a preview loop.
const CONTINUOUS_TURN: Duration = Duration::from_secs(3);
/// The boot's progress runs this long in a preview before its leave.
const BOOT_RAMP: Duration = Duration::from_millis(2400);

/// What the runner saw of the desktop in the last frames (it never asks the desktop's state for more).
#[derive(Default)]
pub struct Seen {
    /// Whether the set folder was read (once, at the first frame).
    pub scanned: bool,
    /// Each shown window's frame (output px) in the last frame: where a closing window was.
    pub rects: HashMap<u64, [f32; 4]>,
    /// Windows placed but not drawn yet: their first frame with a picture starts their open event.
    pub opening: HashSet<u64>,
    /// The focused window and its frame.
    pub focus: Option<(u64, [f32; 4])>,
    /// The notice card while it is shown, and which text it shows (a new text is a new notice).
    pub notice: Option<([f32; 4], u64)>,
}

pub struct Runner {
    pub seen: Seen,
    chosen: String,
    motion: Motion,
    entries: Vec<Entry>,
    current: Option<Rc<Set>>,
    /// The continuous clock is `t_base` at `epoch` and runs on from there under the tempo: a new set starts it at 0,
    /// a new tempo goes on from where it is (A-2 changes the rate, it never makes the motion jump).
    epoch: Duration,
    t_base: f32,
    /// `ctl fx freeze T`: the continuous clock stands at T seconds and asks for no frame.
    pub frozen: Option<f64>,
    plays: Vec<Play>,
    serial: u64,
    said: Option<String>,
    progress: f32,
    preview: Option<Preview>,
    continuous: bool,
}

impl Default for Runner {
    fn default() -> Runner {
        Runner {
            seen: Seen::default(),
            chosen: super::DEFAULT.to_string(),
            motion: Motion::Medium,
            entries: Vec::new(),
            current: None,
            epoch: Duration::ZERO,
            t_base: 0.0,
            frozen: None,
            plays: Vec::new(),
            serial: 0,
            said: None,
            progress: 0.0,
            preview: None,
            continuous: false,
        }
    }
}

impl Runner {
    /// The installed sets as read (`load`), in folder order; the chosen one is looked up again.
    pub fn set_entries(&mut self, entries: Vec<Entry>, now: Duration) {
        self.entries = entries;
        self.resolve(now);
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn chosen(&self) -> &str {
        &self.chosen
    }

    /// The set that plays, if the chosen one is installed and compiled.
    pub fn current(&self) -> Option<&Rc<Set>> {
        self.current.as_ref()
    }

    /// The setting and the tempo: a new set plays from the next frame on, an event under way ends in its own set.
    /// The start screen is no event under way but the chosen set's own (A-3): a boot still starting (the setting came
    /// after the first frame) goes on in the new set, or ends when that has no boot.
    pub fn choose(&mut self, id: &str, motion: Motion, now: Duration) {
        if motion != self.motion {
            self.t_base = self.clock(now);
            self.epoch = now;
            let old = self.motion;
            for p in self.plays.iter_mut().filter(|p| !matches!(p.phase, Phase::Held { .. })) {
                if p.set.progs[p.prog].event.shape() != Shape::OneShot {
                    p.t0 += clock::running(now.saturating_sub(p.began), old);
                    p.began = now;
                }
            }
            self.motion = motion;
        }
        if self.chosen == id {
            return;
        }
        self.chosen = id.to_string();
        self.resolve(now);
        // What stands (a boot still starting, focus and a card after their way in) is the set's look, no event under
        // way: it goes on in the new set's program of its event, or ends when that set has none.
        let current = self.current.clone();
        let standing = |p: &Play| matches!(p.phase, Phase::Starting | Phase::Held { .. });
        let rehome = |p: &mut Play| {
            let event = p.set.progs[p.prog].event;
            let Some((set, prog)) = current.as_ref().and_then(|s| Some((s.clone(), s.event(event)?))) else {
                return false;
            };
            (p.set, p.prog) = (set, prog);
            true
        };
        self.plays.retain_mut(|p| !standing(p) || rehome(p));
    }

    fn resolve(&mut self, now: Duration) {
        let set = self.entries.iter().find(|e| e.id == self.chosen).and_then(|e| match &e.state {
            State::Ready(s) => Some(s.clone()),
            _ => None,
        });
        if set.as_ref().map(|s| s.tag) != self.current.as_ref().map(|s| s.tag) {
            (self.epoch, self.t_base) = (now, 0.0);
        }
        self.current = set;
    }

    /// The sets this frame may draw with (the current one, the preview's, those of the plays under way): the
    /// renderer has their programs, or compiles them again (a new renderer has none).
    pub fn in_use(&self) -> Vec<Rc<Set>> {
        let mut v: Vec<Rc<Set>> = self.current.iter().cloned().collect();
        v.extend(self.preview.as_ref().map(|p| p.set.clone()));
        v.extend(self.plays.iter().map(|p| p.set.clone()));
        v.sort_by_key(|s| s.tag);
        v.dedup_by_key(|s| s.tag);
        v
    }

    /// The next set to compile: the chosen one first.
    pub fn to_compile(&self) -> Option<Rc<Set>> {
        let read = |e: &Entry| match &e.state {
            State::Read(s) => Some(s.clone()),
            _ => None,
        };
        let chosen = self.entries.iter().find(|e| e.id == self.chosen).and_then(read);
        chosen.or_else(|| self.entries.iter().find_map(read))
    }

    /// The renderer compiled the set `tag` (or why not), the first time or in a new renderer (a new output mode, a
    /// GPU reset). Err: the refusal, for the journal. A refused set leaves nothing behind that draws with it: its plays
    /// and its preview end, so no later frame compiles it again.
    pub fn compiled(&mut self, tag: u64, done: Result<(), String>, now: Duration) -> Result<(), (String, String)> {
        let found = self.entries.iter_mut().find_map(|e| match &e.state {
            State::Read(s) | State::Ready(s) if s.tag == tag => Some((s.clone(), e)),
            _ => None,
        });
        // `in_use` and `to_compile` name only listed sets that are not refused.
        let Some((set, e)) = found else { return Err((format!("tag {tag}"), "no such set is offered".into())) };
        let result = match done {
            Ok(()) => {
                e.state = State::Ready(set);
                Ok(())
            }
            Err(why) => {
                e.state = State::Refused(why.clone());
                Err((e.id.clone(), why))
            }
        };
        if result.is_err() {
            self.plays.retain(|p| p.set.tag != tag);
            self.preview.take_if(|v| v.set.tag == tag);
        }
        self.resolve(now);
        result
    }

    /// Why the chosen set plays nothing, once per chosen id and only once its verdict is final.
    pub fn verdict(&mut self) -> Option<Verdict> {
        if self.said.as_deref() == Some(self.chosen.as_str()) {
            return None;
        }
        let v = match self.entries.iter().find(|e| e.id == self.chosen) {
            None => Verdict::Missing(self.chosen.clone()),
            Some(Entry { state: State::Refused(why), name_de, .. }) => {
                Verdict::Refused { id: self.chosen.clone(), name: name_de.clone(), reason: why.clone() }
            }
            Some(Entry { state: State::Read(_), .. }) => return None,
            Some(Entry { state: State::Ready(_), .. }) => {
                self.said = Some(self.chosen.clone());
                return None;
            }
        };
        self.said = Some(self.chosen.clone());
        Some(v)
    }

    fn next_serial(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    /// `event` of `owner` happened: it plays in the current set, cutting what `owner` played (and learning how far
    /// that had come, `Inputs::prev_p`). None: nothing to draw (no set, the set has no such event, or its end picture
    /// at once at `off`).
    pub fn start(&mut self, owner: Owner, event: Event, mut at: Inputs, now: Duration) -> Option<u64> {
        let set = self.current.clone()?;
        let prog = set.event(event);
        at.prev_p = self.look(owner, now).map_or(1.0, |l| l.p);
        self.plays.retain(|p| p.owner != owner);
        self.begin(owner, set, prog?, at, now)
    }

    /// `ctl fx play NAME`: an event's or a variant's program of the current set, with `at`.
    pub fn start_named(&mut self, name: &str, at: Inputs, now: Duration) -> Result<Option<u64>, String> {
        let set = self.current.clone().ok_or("no set plays (the chosen one is missing or refused)")?;
        let prog = set.named(name).ok_or_else(|| format!("the set {} has no program {name}", set.id))?;
        self.plays.retain(|p| p.owner != Owner::Ctl);
        Ok(self.begin(Owner::Ctl, set, prog, at, now))
    }

    fn begin(&mut self, owner: Owner, set: Rc<Set>, prog: usize, at: Inputs, now: Duration) -> Option<u64> {
        let p = &set.progs[prog];
        let len = clock::length(p.def.ms, self.motion);
        let (shape, stands) = (p.event.shape(), stands(p.event));
        let serial = self.next_serial();
        let mut play =
            Play { owner, set, prog, serial, began: now, t0: 0.0, start: now, len, phase: Phase::Run, at, hold: None };
        play.phase = match shape {
            Shape::Boot => Phase::Starting,
            _ if len.is_zero() && stands => self.held(&play, now),
            _ if len.is_zero() => return None,
            _ => Phase::Run,
        };
        self.plays.push(play);
        Some(serial)
    }

    /// The play of `owner` ends at once (focus left, the start screen cut by a key).
    pub fn end(&mut self, owner: Owner) {
        self.plays.retain(|p| p.owner != owner);
    }

    /// The play of `owner` follows its window (a focused window moved).
    pub fn move_to(&mut self, owner: Owner, rect: [f32; 4]) {
        self.plays.iter_mut().filter(|p| p.owner == owner).for_each(|p| p.at.rect = rect);
    }

    /// The owners whose play takes `event`'s inputs (its own program or a variant of it).
    pub fn playing(&self, event: Event) -> Vec<Owner> {
        self.plays.iter().filter(|p| p.set.progs[p.prog].event == event).map(|p| p.owner).collect()
    }

    /// The notice leaves: its way out plays (none at `off`).
    pub fn notice_out(&mut self, now: Duration) {
        let motion = self.motion;
        let Some(p) = self.plays.iter_mut().find(|p| p.owner == Owner::Notice) else { return };
        let len = clock::length(p.set.progs[p.prog].def.ms_out, motion);
        (p.phase, p.start, p.len) = (Phase::Out, now, len);
        self.plays.retain(|p| !(p.owner == Owner::Notice && p.len.is_zero()));
        // A new serial: the card's last picture is taken again (`u_win` of the way out).
        let serial = self.next_serial();
        self.plays.iter_mut().filter(|p| p.owner == Owner::Notice).for_each(|p| p.serial = serial);
    }

    /// The real boot progress 0..1 (`u_progress`): AB's boot steps.
    pub fn boot_progress(&mut self, k: f32) {
        self.progress = if k.is_finite() { k.clamp(0.0, 1.0) } else { 0.0 };
    }

    /// The desktop is ready: the boot's leave plays (with a new old picture), or the start screen goes at once.
    pub fn boot_leave(&mut self, now: Duration) {
        let serial = self.next_serial();
        let motion = self.motion;
        let Some(p) = self.plays.iter_mut().find(|p| p.owner == Owner::Boot && p.phase == Phase::Starting) else {
            return;
        };
        let len = clock::length(p.set.progs[p.prog].def.ms, motion);
        (p.phase, p.start, p.len, p.serial) = (Phase::Leave, now, len, serial);
        self.progress = 1.0;
        self.plays.retain(|p| !(p.owner == Owner::Boot && p.len.is_zero()));
    }

    /// At the frame's start: the parts that ended are gone, a held event stands at its end picture.
    pub fn frame(&mut self, now: Duration) {
        let over = |p: &Play| p.hold.is_none() && clock::progress(p.start, p.len, now).is_none();
        for i in 0..self.plays.len() {
            let p = &self.plays[i];
            if p.phase == Phase::Run && stands(p.set.progs[p.prog].event) && over(p) {
                let at = p.start + p.len;
                let held = self.held(p, at);
                let p = &mut self.plays[i];
                (p.phase, p.start, p.len) = (held, at, Duration::ZERO);
            }
        }
        self.plays.retain(|p| !(matches!(p.phase, Phase::Run | Phase::Leave | Phase::Out) && over(p)));
    }

    /// The continuous clock (`T`, and `u_t` of ambient and assistant): seconds since the set was chosen, under the
    /// tempo.
    pub fn time(&self, now: Duration) -> f32 {
        match self.frozen {
            Some(t) => t as f32,
            None => self.clock(now),
        }
    }

    fn clock(&self, now: Duration) -> f32 {
        self.t_base + clock::running(now.saturating_sub(self.epoch), self.motion)
    }

    /// A play's `u_t` and the clock `T` at `now` under the tempo in force.
    fn clocks(&self, p: &Play, now: Duration) -> (f32, f32) {
        let t = match p.set.progs[p.prog].event.shape() {
            Shape::OneShot => now.saturating_sub(p.began).as_secs_f32(),
            _ => p.t0 + clock::running(now.saturating_sub(p.began), self.motion),
        };
        (t, self.clock(now))
    }

    /// `p` comes to stand at `at`: its picture is the one of that moment.
    fn held(&self, p: &Play, at: Duration) -> Phase {
        let (t, time) = self.clocks(p, at);
        Phase::Held { t, time }
    }

    /// What the play of `owner` shows now; one that stands shows the picture of the moment it came to stand.
    pub fn look(&self, owner: Owner, now: Duration) -> Option<Look> {
        let p = self.plays.iter().find(|p| p.owner == owner)?;
        let def = &p.set.progs[p.prog].def;
        let raw = |len| p.hold.or_else(|| clock::progress(p.start, len, now)).unwrap_or(1.0);
        let pr = match p.phase {
            Phase::Run | Phase::Leave => def.curve.at(raw(p.len)),
            Phase::Held { .. } => 1.0,
            Phase::Starting => 0.0,
            Phase::Out => 1.0 - def.curve.at(raw(p.len)),
        };
        let (t, time) = match p.phase {
            Phase::Held { t, time } => (t, time),
            _ => self.clocks(p, now),
        };
        Some(Look {
            set: p.set.clone(),
            prog: p.prog,
            serial: p.serial,
            p: pr,
            t,
            time: self.frozen.map_or(time, |f| f as f32),
            at: p.at,
            phase: p.phase,
        })
    }

    /// The boot's `u_progress`.
    pub fn progress(&self) -> f32 {
        self.progress
    }

    /// `ctl fx hold K|off`: every play stands at progress K (the measuring round's still picture), or goes on.
    pub fn hold(&mut self, k: Option<f32>) {
        self.plays.iter_mut().for_each(|p| p.hold = k);
    }

    /// `ctl fx stop`: every play ends.
    pub fn stop(&mut self) {
        self.plays.clear();
    }

    /// What `ctl fx` says of the plays: `owner:program[@k]`.
    pub fn report(&self) -> String {
        let v: Vec<String> = self
            .plays
            .iter()
            .map(|p| {
                format!(
                    "{:?}:{}{}",
                    p.owner,
                    p.set.progs[p.prog].name,
                    p.hold.map_or(String::new(), |k| format!("@{k}"))
                )
            })
            .collect();
        if v.is_empty() { "none".into() } else { v.join(",").to_lowercase() }
    }

    /// A continuous part was drawn in this frame (so the next one is wanted).
    pub fn shown_continuous(&mut self) {
        self.continuous = true;
    }

    /// After the frame's elements: how soon the next frame is wanted (None: no motion asks). A preview the frame
    /// did not draw (its page went) ends here.
    pub fn step(&mut self, refresh: Duration) -> Option<Duration> {
        let running = |p: &Play| p.hold.is_none() && matches!(p.phase, Phase::Run | Phase::Leave | Phase::Out);
        if self.preview.as_ref().is_some_and(|v| !v.drawn) {
            self.preview = None;
        }
        let preview = self.preview.as_mut().map(|v| std::mem::replace(&mut v.drawn, false)).unwrap_or(false);
        let playing = self.plays.iter().any(running) || preview && self.motion != Motion::Off;
        let continuous = std::mem::replace(&mut self.continuous, false) && self.frozen.is_none();
        let next = clock::step(playing, continuous, self.motion, refresh);
        let still = self.preview.as_ref().filter(|_| preview && self.motion == Motion::Off).map(|v| v.turn_left.max(refresh));
        match (next, still) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The page's preview of the set `id`, all its events in turn or only `what` once; one at a time (a new one
    /// replaces the old). Err: why not (the set is not offered, or has no such program).
    pub fn preview(
        &mut self,
        id: &str,
        what: Option<&str>,
        area: Option<[i32; 4]>,
        now: Duration,
    ) -> Result<(), String> {
        let e = self.entries.iter().find(|e| e.id == id).ok_or_else(|| format!("no set {id}"))?;
        let State::Ready(set) = &e.state else { return Err(format!("the set {id} is not offered")) };
        let set = set.clone();
        let only = match what {
            Some(n) => Some(set.named(n).ok_or_else(|| format!("the set {id} has no program {n}"))?),
            None => None,
        };
        let serial = self.next_serial();
        self.preview = Some(Preview { set, only, start: now, serial, drawn: true, area, turn_left: Duration::ZERO });
        Ok(())
    }

    pub fn preview_stop(&mut self) {
        self.preview = None;
    }

    /// The card `ctl fx preview` gave, while its preview plays.
    pub fn preview_area(&self) -> Option<[i32; 4]> {
        self.preview.as_ref().and_then(|v| v.area)
    }

    /// The event the preview shows at `now` (it does not count as drawn).
    pub fn preview_event(&self, now: Duration) -> Option<Event> {
        let v = self.preview.as_ref()?;
        let (prog, _, _) = turn(&v.set, v.only, self.motion, now.saturating_sub(v.start))?;
        Some(v.set.progs[prog].event)
    }

    /// The preview's picture now (and it counts as drawn); None once a one-event preview is over.
    pub fn preview_look(&mut self, now: Duration) -> Option<PreviewLook> {
        let motion = self.motion;
        let v = self.preview.as_mut()?;
        let elapsed = now.saturating_sub(v.start);
        let Some((prog, at, round)) = turn(&v.set, v.only, motion, elapsed) else {
            self.preview = None;
            return None;
        };
        v.drawn = true;
        v.turn_left = span(&v.set, prog, motion).saturating_sub(at);
        let def = &v.set.progs[prog].def;
        let len = clock::length(def.ms, motion);
        let k = |o: Duration, l: Duration| {
            if l.is_zero() { 1.0 } else { def.curve.at((o.as_secs_f64() / l.as_secs_f64()).min(1.0) as f32) }
        };
        let (mut p, mut progress, mut leaving) = (0.0, 0.0, false);
        match v.set.progs[prog].event {
            Event::Notice => {
                let out = clock::length(def.ms_out, motion);
                p = match at {
                    _ if at < len => k(at, len),
                    _ if at < len + NOTICE_HELD => 1.0,
                    _ => 1.0 - k(at - len - NOTICE_HELD, out),
                };
            }
            Event::Boot => {
                progress = (at.as_secs_f32() / BOOT_RAMP.as_secs_f32()).min(1.0);
                leaving = at >= BOOT_RAMP;
                p = if leaving { k(at - BOOT_RAMP, len) } else { 0.0 };
            }
            e if e.shape() == Shape::Continuous => {}
            _ => p = k(at, len),
        }
        // A new old picture for each turn of the loop.
        let serial = v.serial.wrapping_mul(1 << 20).wrapping_add(round);
        Some(PreviewLook { set: v.set.clone(), prog, serial, p, t: clock::running(at, motion), progress, leaving })
    }
}

/// Whether the event stands at its end picture after its way in, while it lasts: focus while the window has it, the
/// notice while its card is shown.
fn stands(e: Event) -> bool {
    matches!(e, Event::Focus | Event::Notice)
}

/// How long `prog` takes in a preview.
fn span(set: &Set, prog: usize, m: Motion) -> Duration {
    let def = &set.progs[prog].def;
    let len = clock::length(def.ms, m);
    match set.progs[prog].event {
        Event::Notice => len + NOTICE_HELD + clock::length(def.ms_out, m) + REST,
        Event::Boot => BOOT_RAMP + len + REST,
        e if e.shape() == Shape::Continuous => CONTINUOUS_TURN,
        _ => len + REST,
    }
}

/// Which program a preview `elapsed` into it shows, how far into its turn, and which round of the loop it is in.
/// `only`: that one once, then None; else every event's program in the spec's order, round after round.
fn turn(set: &Set, only: Option<usize>, m: Motion, elapsed: Duration) -> Option<(usize, Duration, u64)> {
    if let Some(prog) = only {
        return (elapsed < span(set, prog, m)).then_some((prog, elapsed, 0));
    }
    let progs: Vec<usize> = Event::ALL.iter().filter_map(|e| set.event(*e)).collect();
    let total: Duration = progs.iter().map(|p| span(set, *p, m)).sum();
    if total.is_zero() {
        return None;
    }
    let round = (elapsed.as_nanos() / total.as_nanos()) as u64;
    let mut at = Duration::from_nanos((elapsed.as_nanos() % total.as_nanos()) as u64);
    for p in progs {
        let s = span(set, p, m);
        if at < s {
            return Some((p, at, round * 16 + p as u64));
        }
        at -= s;
    }
    None
}

#[cfg(test)]
#[path = "runner_tests.rs"]
mod tests;

//! The runner on the desktop: what bitscomp tells it (a window placed, closed or minimised, a switch, the notice, the
//! boot), what it reads once (the set folder) and compiles before a frame uses it, and the set elements it puts into
//! the frame at their places. Every hook only notes what happened and asks for a frame: the window is mapped, focused
//! and gets its keys as before (spec §3, input first).

use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

use super::draw::{SetDraw, Tex, Uniforms};
use super::load::{self, Set};
use super::runner::{Entry, Inputs, Owner, Phase, State, Verdict};
use super::{DEFAULT, DIR, Event, KEY, Part};
use crate::fx::{FxElement, Key, Kind};
use crate::layout::{Placement, Rect};
use crate::render::CompRenderer;
use crate::state::App;
use crate::win::Window;

fn f4(r: Rect) -> [f32; 4] {
    [r.x as f32, r.y as f32, r.w as f32, r.h as f32]
}

/// A rect of the runner's inputs on the pixel grid.
fn grid(r: [f32; 4]) -> Rect {
    let [x, y, w, h] = r.map(|v| v.round() as i32);
    Rect { x, y, w, h }
}

fn arr(r: Rect) -> [i32; 4] {
    [r.x, r.y, r.w, r.h]
}

pub fn px(app: &App, r: Rect) -> [i32; 4] {
    arr(crate::header::px_rect(r, app.theme.scale))
}

fn output(app: &App) -> (i32, i32) {
    crate::chrome_render::wallpaper::output_px(app)
}

fn screen(app: &App) -> Rect {
    let (w, h) = output(app);
    Rect { x: 0, y: 0, w, h }
}

/// A set's `reach` (px at a 1440 px high output) on this output.
fn reach(set: &Set, prog: usize, out_h: i32) -> i32 {
    (set.progs[prog].def.reach as f32 * out_h as f32 / 1440.0).ceil() as i32
}

/// The pictures `prog` reads; the others are never made.
fn read(set: &Set, prog: usize, tex: [Tex; 3]) -> [Tex; 3] {
    let samples = set.progs[prog].samples;
    [0, 1, 2].map(|i| if samples[i] { tex[i] } else { Tex::None })
}

/// Whether the set element `e` draws something held out of the frame (an opening window, the notice card coming).
pub fn holds(e: &FxElement) -> bool {
    matches!(&e.kind, Kind::Set(d) if matches!(d.tex[0], Tex::Hidden(_)))
}

fn refused(id: &str, why: &str) {
    crate::report::warn(
        "animset.refused",
        &format!("id={} reason={}", svcevents::q(id), svcevents::q(super::first_line(why))),
    );
}

/// The set folder, read once: every set checked; a refused one is said (journal) and listed with its reason.
fn scan(app: &mut App, now: std::time::Duration) {
    let dir = Path::new(DIR);
    let folders = match load::folders(dir) {
        Ok(v) => v,
        Err(e) => {
            crate::report::warn("animset.dir", &format!("dir={DIR} err={}", svcevents::q(&e)));
            Vec::new()
        }
    };
    let mut entries = Vec::new();
    for (i, f) in folders.iter().enumerate() {
        match load::read(dir, f, i as u64 + 1) {
            Ok(set) => entries.push(Entry {
                id: set.id.clone(),
                name_de: set.name_de.clone(),
                name_en: set.name_en.clone(),
                state: State::Read(Rc::new(set)),
            }),
            Err(why) => {
                refused(f, &why);
                entries.push(Entry {
                    id: f.clone(),
                    name_de: String::new(),
                    name_en: String::new(),
                    state: State::Refused(why),
                });
            }
        }
    }
    eprintln!(
        "bitscomp: animation sets: {} in {DIR} ({}), chosen {}",
        entries.len(),
        folders.join(", "),
        app.sets.chosen()
    );
    app.sets.set_entries(entries, now);
}

/// Says once why the chosen set plays no motion (journal and a notice), when the setting is known: settingsd answered,
/// there is none, or the boot scene's wait for it is over.
fn say(app: &mut App) {
    let settled = app.settings_live
        || app.settings_writer.is_none()
        || app.start.elapsed() >= crate::chrome_render::boot::SETTINGS_WAIT;
    if !settled {
        return;
    }
    let text = match app.sets.verdict() {
        None => return,
        Some(Verdict::Missing(id)) => {
            crate::report::warn("animset.missing", &format!("id={} dir={DIR}", svcevents::q(&id)));
            format!("Animationen: Das Set „{id}“ ist nicht installiert. Bis du ein anderes wählst, bewegt sich nichts.")
        }
        Some(Verdict::Refused { id, name, reason }) => {
            eprintln!("bitscomp: animation set {id} chosen but refused ({}); no motion", super::first_line(&reason));
            let name = if name.is_empty() { id } else { name };
            format!(
                "Animationen: Das Set „{name}“ ist kaputt und wird nicht benutzt. Bis du ein anderes wählst, bewegt sich nichts."
            )
        }
    };
    app.notice(text);
}

impl App {
    /// From `apply_settings`: the chosen set (`desktop.animset`, else licht) and the tempo (`theme.motion`). AS-4:
    /// until settingsd answers, the set the kernel's boot screen showed is the setting as the kernel read it.
    pub fn anim_apply(&mut self) {
        let early = if self.settings_live { None } else { self.boot_set() };
        let id = crate::chrome_render::boot::chosen(self.settings.text(KEY), early, DEFAULT);
        let motion = self.theme.motion;
        self.sets.choose(&id, motion, crate::pacer::now());
        self.needs_frame = true;
    }

    /// `place_new`, an unminimised window: its first frame with a picture starts its open event.
    pub fn anim_placed(&mut self, w: &Window) {
        self.sets.seen.opening.insert(crate::ctl::win_id(w));
    }

    /// A window closed or was minimised: its close event plays from where it was in the last frame (a window never
    /// shown plays none), towards its chip when minimised.
    pub fn anim_closed(&mut self, w: &Window, minimised: bool) {
        let id = crate::ctl::win_id(w);
        self.sets.seen.opening.remove(&id);
        let Some(rect) = self.sets.seen.rects.get(&id).copied() else {
            self.sets.end(Owner::Window(id));
            return;
        };
        let to = match minimised.then(|| self.ws.minimized.iter().position(|m| &m.win == w)).flatten() {
            Some(i) => {
                let c = self.chrome();
                let chip = if c.list_shown { c.min_items.get(i).copied().or(c.min_more) } else { None };
                chip.map(|r| f4(crate::header::px_rect(r, self.theme.scale)))
            }
            None => None,
        };
        let to = to.unwrap_or([rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0, 0.0, 0.0]);
        self.sets.start(
            Owner::Window(id),
            Event::WindowClose,
            Inputs { rect, to, ..Inputs::default() },
            crate::pacer::now(),
        );
        self.needs_frame = true;
    }

    /// The workspace shown changed: the switch plays from the new workspace's entry in the list (else the wipe's
    /// centre of the design, 50 % / 56 %).
    pub fn anim_switch(&mut self) {
        let (w, h) = output(self);
        let c = self.chrome();
        let pill = c.list_shown.then(|| c.ws_items.get(self.desk.active).copied()).flatten();
        let from = match pill {
            Some(r) => {
                let p = crate::header::px_rect(r, self.theme.scale);
                [(p.x + p.w / 2) as f32, (p.y + p.h / 2) as f32]
            }
            None => [w as f32 * 0.5, h as f32 * 0.56],
        };
        let at = Inputs { rect: [0.0, 0.0, w as f32, h as f32], from, ..Inputs::default() };
        self.sets.start(Owner::Switch, Event::WorkspaceSwitch, at, crate::pacer::now());
        self.needs_frame = true;
    }

    /// The boot scene came up: the set's boot event runs until the desktop is ready.
    pub fn anim_boot_begin(&mut self) {
        let (w, h) = output(self);
        let at = Inputs { rect: [0.0, 0.0, w as f32, h as f32], ..Inputs::default() };
        self.sets.start(Owner::Boot, Event::Boot, at, crate::pacer::now());
        self.needs_frame = true;
    }

    /// The real boot progress 0..1 (`u_progress`), from the boot steps.
    pub fn anim_boot_progress(&mut self, k: f32) {
        if (k - self.sets.progress()).abs() > f32::EPSILON {
            self.sets.boot_progress(k);
            self.needs_frame = true;
        }
    }

    /// The desktop is ready: the boot's leave plays over it.
    pub fn anim_boot_leave(&mut self) {
        self.sets.boot_leave(crate::pacer::now());
        self.needs_frame = true;
    }

    /// The boot scene ends at once (a key, Bewegung aus): no leave.
    pub fn anim_boot_cut(&mut self) {
        self.sets.end(Owner::Boot);
        self.needs_frame = true;
    }

    /// The settings page's preview of the set `id`, every event in turn or only `what` (an event's or a variant's
    /// name), at most one at a time (a new one replaces it); it plays while a frame draws it: the page with
    /// `anim_preview_element` at its card (`area` None), or `ctl fx preview` over everything at `area`.
    pub fn anim_preview(&mut self, id: &str, what: Option<&str>, area: Option<[i32; 4]>) -> Result<(), String> {
        self.sets.preview(id, what, area, crate::pacer::now())?;
        self.needs_frame = true;
        Ok(())
    }

    pub fn anim_preview_stop(&mut self) {
        self.sets.preview_stop();
        self.needs_frame = true;
    }

    /// The preview's element in its card `area` (output px): the card is the set's whole output (`R` its size,
    /// `u_origin` its corner, the board sizes scaled down with it), the event's rectangles stand in it, and the
    /// pictures are what the card showed: `u_win` its window box, `u_old` the whole card.
    pub fn anim_preview_element(&mut self, area: [i32; 4]) -> Option<FxElement> {
        let look = self.sets.preview_look(crate::pacer::now())?;
        let (w, h) = (area[2] as f32, area[3] as f32);
        let event = look.set.progs[look.prog].event;
        let mut u = base_of(&self.theme, [area[0] as f32, area[1] as f32], [w, h], area, look.t);
        // The card is 16:9 as the output: one factor fits both axes.
        let small = h / output(self).1.max(1) as f32;
        u.scale *= small;
        u.radius = u.radius.map(|r| r * small);
        let rect = [0.22 * w, 0.22 * h, 0.56 * w, 0.56 * h];
        (u.rect, u.look, u.prev, u.prev_p) = (rect, rect, [0.04 * w, 0.3 * h, 0.3 * w, 0.4 * h], 1.0);
        (u.to, u.from) = ([0.44 * w, 0.9 * h, 0.12 * w, 0.06 * h], [0.5 * w, 0.56 * h]);
        (u.p, u.ut, u.progress) = (look.p, look.t, look.progress);
        u.part = Part::Whole as u8 as f32;
        if event == Event::Ambient {
            (u.part, u.rect) = (Part::Ground as u8 as f32, [0.0, 0.0, w, h]);
        }
        if event == Event::Assistant {
            let s = w.min(h) * 0.3;
            u.rect = [(w - s) / 2.0, (h - s) / 2.0, s, s];
            u.part = Part::RingTop as u8 as f32;
            u.state = (look.t / 2.0).floor() % 5.0;
            u.color = self.theme.claude;
        }
        let win = [area[0] as f32 + rect[0], area[1] as f32 + rect[1], rect[2], rect[3]];
        let win = Tex::Cut { serial: look.serial, rect: arr(grid(win)) };
        let card = Tex::Cut { serial: look.serial, rect: area };
        let tex = if event == Event::Boot && !look.leaving { [Tex::None; 3] } else { [win, card, Tex::Live] };
        let tex = read(&look.set, look.prog, tex);
        Some(element(self, ("set-preview", 0), &look.set, look.prog, area, u, tex))
    }

    /// `ctl fx play NAME [K]`: a program of the current set by name, with the focused window (or the middle of the
    /// screen) as its window and the whole screen as its pictures.
    pub fn anim_play(&mut self, name: &str, hold: Option<f32>) -> Result<String, String> {
        let (w, h) = output(self);
        let mid = [w as f32 * 0.25, h as f32 * 0.25, w as f32 * 0.5, h as f32 * 0.5];
        let rect = self.sets.seen.focus.map_or(mid, |(_, r)| r);
        let at = Inputs {
            rect,
            to: [w as f32 * 0.5, h as f32 - 1.0, 0.0, 0.0],
            from: [w as f32 * 0.5, h as f32 * 0.56],
            prev: mid,
            // The window before at its full light, as after a focus that stood.
            prev_p: 1.0,
        };
        let started = self.sets.start_named(name, at, crate::pacer::now())?;
        if started.is_some() && hold.is_some() {
            self.sets.hold(hold);
        }
        self.needs_frame = true;
        Ok(match started {
            Some(_) => format!("playing {name}"),
            None => format!("{name}: its end picture at once (Bewegung aus)"),
        })
    }

    /// For `ctl fx`: the set that plays, the chosen one, the plays and every installed set's verdict.
    pub fn anim_report(&self) -> String {
        let sets: Vec<String> = self
            .sets
            .entries()
            .iter()
            .map(|e| format!("{}:{}", e.id, e.state.word()))
            .collect();
        format!(
            "set={} chosen={} plays={} sets={}",
            self.sets.current().map_or("none", |s| s.id.as_str()),
            self.sets.chosen(),
            self.sets.report(),
            if sets.is_empty() { "none".to_string() } else { sets.join(",") }
        )
    }
}

/// The base uniforms in the theme `th` of an element on an output `size` px big whose corner is `origin` (a preview's
/// card) and whose own place is `area` (output px). AS-4: the build draws a set's still start picture with them in the
/// built-in theme, as bitscomp's first frame has it before settingsd answers.
pub fn base_of(th: &crate::theme::Theme, origin: [f32; 2], size: [f32; 2], area: [i32; 4], t: f32) -> Uniforms {
    Uniforms {
        r: size,
        t,
        a: crate::fx::plan::rgb(th.accent),
        dark: if th.dark { 1.0 } else { 0.0 },
        scale: th.board as f32,
        glow: th.glow[3],
        bg: th.bg,
        radius: [th.radius as f32 * th.scale as f32, th.radius_card as f32 * th.board as f32],
        origin,
        area: area.map(|v| v as f32),
        ..Uniforms::default()
    }
}

fn element(app: &mut App, key: Key, set: &Set, prog: usize, area: [i32; 4], u: Uniforms, tex: [Tex; 3]) -> FxElement {
    app.fx.element(key, area, Kind::Set(Box::new(SetDraw { tag: set.tag, prog, u, tex })))
}

fn key_of(owner: Owner) -> Key {
    match owner {
        Owner::Window(id) => ("set-window", id),
        Owner::Switch => ("set-switch", 0),
        Owner::Focus => ("set-focus", 0),
        Owner::Notice => ("set-notice", 0),
        Owner::Boot => ("set-boot", 0),
        Owner::Ctl => ("set-ctl", 0),
    }
}

/// The element of `owner`'s play, if it plays.
fn play(app: &mut App, owner: Owner) -> Option<FxElement> {
    let now = crate::pacer::now();
    let look = app.sets.look(owner, now)?;
    let full = screen(app);
    let prog = &look.set.progs[look.prog];
    let event = prog.event;
    if event == Event::Boot && look.phase == Phase::Starting && prog.def.still {
        return None;
    }
    if look.paced() {
        app.sets.shown_continuous();
    }
    let at = look.at;
    let area = match event {
        Event::WorkspaceSwitch | Event::Boot => full,
        _ => {
            let mut around = grid(at.rect);
            if event == Event::WindowClose {
                around = around.union(grid(at.to));
            }
            if event == Event::Focus && at.prev[2] > 0.0 && at.prev[3] > 0.0 {
                around = around.union(grid(at.prev));
            }
            around.grow(reach(&look.set, look.prog, full.h)).clip(full)?
        }
    };
    let mut u = base_of(&app.theme, [0.0, 0.0], [full.w as f32, full.h as f32], arr(area), look.time);
    (u.rect, u.to, u.from, u.prev, u.prev_p, u.look) = (at.rect, at.to, at.from, at.prev, at.prev_p, at.rect);
    (u.p, u.ut, u.progress, u.part) = (look.p, look.t, app.sets.progress(), Part::Whole as u8 as f32);
    let old = Tex::Cut { serial: look.serial, rect: arr(full) };
    let own = arr(grid(at.rect));
    let last = Tex::Cut { serial: look.serial, rect: own };
    let tex = match (owner, event, look.phase) {
        (Owner::Window(_), Event::WindowOpen, _) | (Owner::Notice, Event::Notice, Phase::Run) => {
            [Tex::Hidden(own), Tex::None, Tex::None]
        }
        (_, Event::WindowOpen | Event::WindowClose, _) | (_, Event::Notice, Phase::Run | Phase::Out) => {
            [last, Tex::None, Tex::None]
        }
        (_, Event::WorkspaceSwitch, _) | (_, Event::Boot, Phase::Leave) => [Tex::None, old, Tex::Live],
        _ => [Tex::None; 3],
    };
    let tex = read(&look.set, look.prog, tex);
    Some(element(app, key_of(owner), &look.set, look.prog, arr(area), u, tex))
}

/// The plays over every window and bar (`render::build_elements`' overlay layer, under the installer's overlay and
/// the pointer): `ctl fx play` and `ctl fx preview`, the switch, the closing windows, the boot.
pub fn overlays(app: &mut App) -> Vec<FxElement> {
    let mut out: Vec<FxElement> =
        app.sets.preview_area().and_then(|a| app.anim_preview_element(a)).into_iter().collect();
    let mut owners = vec![Owner::Ctl, Owner::Switch, Owner::Boot];
    owners.extend(app.sets.playing(Event::WindowClose).into_iter().filter(|o| matches!(o, Owner::Window(_))));
    out.extend(owners.into_iter().filter_map(|o| play(app, o)));
    out
}

/// The set elements at the windows' own places in this frame: an opening window's (drawn by the set; its own
/// elements held out of the frame when the program reads `u_win`, `holds`), and the focus's (over the focused
/// window).
pub struct WindowLooks {
    pub open: Vec<Option<FxElement>>,
    pub focus: Option<(usize, FxElement)>,
}

/// Notes where each window is and which has the focus, starts the open events and plays the windows' events.
pub fn windows(app: &mut App, placements: &[Placement<Window>]) -> WindowLooks {
    let now = crate::pacer::now();
    let id_of = |p: &Placement<Window>| crate::ctl::win_id(&p.win);
    let shown: Vec<(usize, u64, [f32; 4])> = placements
        .iter()
        .enumerate()
        .filter(|(_, p)| p.visible)
        .map(|(i, p)| (i, id_of(p), f4(crate::header::px_rect(p.frame, app.theme.scale))))
        .collect();
    app.sets.seen.rects = shown.iter().map(|&(_, id, r)| (id, r)).collect();
    // A placed window's open event starts with its first picture when it is shown then, on this workspace and not
    // under fullscreen (spec §2: when the toplevel maps); one placed elsewhere or shown otherwise plays none.
    let opening = std::mem::take(&mut app.sets.seen.opening);
    for id in opening {
        let Some(i) = placements.iter().position(|p| id_of(p) == id) else { continue };
        let p = &placements[i];
        if p.win.bbox().is_empty() {
            app.sets.seen.opening.insert(id);
        } else if let Some(&(_, _, rect)) = shown.iter().find(|s| s.0 == i).filter(|_| !p.fullscreen) {
            app.sets.start(Owner::Window(id), Event::WindowOpen, Inputs { rect, ..Inputs::default() }, now);
        }
    }
    let mut open = vec![None; placements.len()];
    for &(i, id, rect) in shown.iter().filter(|s| !placements[s.0].fullscreen) {
        let opening =
            app.sets.look(Owner::Window(id), now).is_some_and(|l| l.set.progs[l.prog].event == Event::WindowOpen);
        if opening {
            app.sets.move_to(Owner::Window(id), rect);
            open[i] = play(app, Owner::Window(id));
        }
    }
    let focused = shown.iter().find(|&&(i, _, _)| placements[i].focused && !placements[i].fullscreen).copied();
    let before = app.sets.seen.focus;
    match (focused, before) {
        (Some((_, id, rect)), Some((was, _))) if id == was => app.sets.move_to(Owner::Focus, rect),
        (Some((_, _, rect)), before) => {
            let prev = before.map_or([0.0; 4], |(_, r)| r);
            app.sets.start(Owner::Focus, Event::Focus, Inputs { rect, prev, ..Inputs::default() }, now);
        }
        (None, _) => app.sets.end(Owner::Focus),
    }
    app.sets.seen.focus = focused.map(|(_, id, r)| (id, r));
    let focus = focused.and_then(|(i, _, _)| Some((i, play(app, Owner::Focus)?)));
    WindowLooks { open, focus }
}

/// The notice card (`chrome_render::over`, `card` in output px): its way in when it comes or its text changes, out
/// when it goes; the element over the card. While it comes in, the card is held out of the frame and drawn by the
/// set (`holds`); on its way out the set draws the card's last picture.
pub fn notice(app: &mut App, card: Option<([i32; 4], &str)>) -> Option<FxElement> {
    use std::hash::{Hash, Hasher};
    let now = crate::pacer::now();
    let card = card.map(|(r, text)| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        (r.map(|v| v as f32), h.finish())
    });
    // A new text while the card still comes in goes on with its way in (spec §3: no jump back to its start); once
    // it stands, a new text is a new notice.
    let coming = app.sets.look(Owner::Notice, now).is_some_and(|l| l.phase == Phase::Run);
    match (app.sets.seen.notice, card) {
        (Some((_, was)), Some((r, text))) if was == text || coming => app.sets.move_to(Owner::Notice, r),
        (_, Some((rect, _))) => {
            app.sets.start(Owner::Notice, Event::Notice, Inputs { rect, ..Inputs::default() }, now);
        }
        (Some(_), None) => app.sets.notice_out(now),
        (None, None) => {}
    }
    app.sets.seen.notice = card;
    play(app, Owner::Notice)
}

/// The set's program drawing `part` now: none under the start screen (nothing moves there), when no set plays, when
/// the set has no program for the part's event, or when its `parts` leave the part out. Where none draws, the still
/// look stays (`parts`, A-4).
pub fn drawer(app: &App, part: Part) -> Option<(Rc<Set>, usize)> {
    if app.boot_shown() {
        return None;
    }
    let set = app.sets.current()?;
    let prog = set.event(part.event()?)?;
    set.progs[prog].def.parts.contains(&part).then(|| (set.clone(), prog))
}

/// A continuous part at its place: `area` where today's still look leaves it room (output px), `rect` the still box
/// the shader draws around (`u_rect`). None: no set draws the part (`drawer`), or it lies off the screen.
pub fn part(app: &mut App, part: Part, area: Rect, rect: [f32; 4]) -> Option<FxElement> {
    let (set, prog) = drawer(app, part)?;
    let now = crate::pacer::now();
    let full = screen(app);
    let area = area.union(grid(rect).grow(reach(&set, prog, full.h))).clip(full)?;
    let t = app.sets.time(now);
    let mut u = base_of(&app.theme, [0.0, 0.0], [full.w as f32, full.h as f32], arr(area), t);
    (u.rect, u.look, u.ut, u.part) = (rect, rect, t, part as u8 as f32);
    if set.progs[prog].event == Event::Assistant {
        let ring = app.desk.ring;
        u.state = super::state(ring).0;
        u.color = if ring == crate::desk::Ring::Waiting { app.theme.warm } else { app.theme.claude };
    }
    app.sets.shown_continuous();
    Some(element(app, ("set-part", part as u64), &set, prog, arr(area), u, [Tex::None; 3]))
}

/// Before the frame's elements: the folder read once, the chosen set compiled before this frame uses it (and one
/// other set per frame after it, so the page can offer them), its verdict said, the plays moved on.
pub fn frame_begin<R: CompRenderer>(app: &mut App, r: &mut R) {
    let now = crate::pacer::now();
    if !app.sets.seen.scanned {
        app.sets.seen.scanned = true;
        app.anim_apply();
        scan(app, now);
    }
    let mut n = 0;
    while let Some(set) = app.sets.to_compile() {
        let chosen = set.id == app.sets.chosen();
        let t0 = Instant::now();
        let done = r.set_compile(&set);
        let ms = t0.elapsed().as_millis();
        match &done {
            Ok(()) => eprintln!("bitscomp: animation set {}: {} programs compiled in {ms} ms", set.id, set.progs.len()),
            Err(e) => eprintln!("bitscomp: animation set {}: refused after {ms} ms: {}", set.id, super::first_line(e)),
        }
        if let Err((id, why)) = app.sets.compiled(set.tag, done, now) {
            refused(&id, &why);
        }
        n += 1;
        if !chosen || n >= 2 {
            break;
        }
    }
    // A new renderer (another output mode, after a GPU reset) has no set programs yet: they come back before use.
    for set in app.sets.in_use() {
        if let Err((id, why)) = app.sets.compiled(set.tag, r.set_compile(&set), now) {
            refused(&id, &why);
        }
    }
    say(app);
    app.sets.frame(now);
}

/// After the frame's elements: the next frame the motion wants (the loop's wake, `Fx::due`).
pub fn frame_end(app: &mut App) {
    match app.sets.step(app.refresh) {
        Some(step) => app.fx.shown(app.frame_time, step),
        None => app.fx.still(),
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "app_wl_tests.rs"]
mod wl_tests;

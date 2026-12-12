//! AS-1: the desktop's motion as exchangeable animation sets (plan/spec/animation-sets.md, Georg 18.11. and 04.12.).
//! A set is a folder of data, never code: `set.json` and one GLSL ES 1.00 fragment shader per event, installed under
//! [`DIR`]. The runner reads and checks every installed set once (`load`, `manifest`), compiles each set's programs
//! once through the renderer (`fx_gl::sets`), plays the events of the chosen set with their inputs (`runner`, the
//! hooks in `app`), and changes the set on the next frame. What is still (glass, shadows, glows, scanlines, the HUD
//! corner brackets) is no part of a set (A-4): `fx::plan` draws it the same for every set.
//!
//! The contract the other lanes build against is written "as built" in plan/spec/animation-sets.md §7.

pub mod app;
pub mod clock;
pub mod curve;
pub mod draw;
pub mod load;
pub mod manifest;
pub mod parts;
pub mod runner;
pub mod source;

#[cfg(test)]
mod clock_tests;
#[cfg(test)]
mod licht_tests;
#[cfg(test)]
mod manifest_tests;
#[cfg(test)]
mod shipped_tests;
#[cfg(test)]
pub(crate) mod test_set;

/// The sets' folder, the setting that names the chosen set and its default: one place for bitscomp, settingsd and
/// the kernel's boot screen (`animsetid`).
pub use animsetid::{DEFAULT, DIR, KEY};

/// The first line of a refusal's reason: the journal line and the page show only it.
pub fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

/// The events of spec §2, in the spec's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Event {
    WindowOpen,
    WindowClose,
    WorkspaceSwitch,
    Focus,
    Notice,
    Assistant,
    Ambient,
    Boot,
}

/// How an event runs in time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Plays its `ms` once (u_p 0..1) and is gone.
    OneShot,
    /// Plays its `ms` once, then stands at u_p 1 while it lasts (focus: while the window has it). Standing, it is the
    /// still picture of the moment it came to stand: its u_t and T stand (a later tempo or set changes neither), it
    /// asks for no frame of its own (`runner::Look::paced`), and a window that moves draws it again (spec 7.4).
    Held,
    /// Runs while shown, u_t its clock.
    Continuous,
    /// Continuous while the desktop starts (u_progress), then its leave plays `ms` (u_p 0..1).
    Boot,
}

impl Event {
    pub const ALL: [Event; 8] = [
        Event::WindowOpen,
        Event::WindowClose,
        Event::WorkspaceSwitch,
        Event::Focus,
        Event::Notice,
        Event::Assistant,
        Event::Ambient,
        Event::Boot,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Event::WindowOpen => "window-open",
            Event::WindowClose => "window-close",
            Event::WorkspaceSwitch => "workspace-switch",
            Event::Focus => "focus",
            Event::Notice => "notice",
            Event::Assistant => "assistant",
            Event::Ambient => "ambient",
            Event::Boot => "boot",
        }
    }

    pub fn from_name(s: &str) -> Option<Event> {
        Event::ALL.into_iter().find(|e| e.name() == s)
    }

    pub fn shape(self) -> Shape {
        match self {
            Event::WindowOpen | Event::WindowClose | Event::WorkspaceSwitch | Event::Notice => Shape::OneShot,
            Event::Focus => Shape::Held,
            Event::Assistant | Event::Ambient => Shape::Continuous,
            Event::Boot => Shape::Boot,
        }
    }

    /// The `#define` a shader file shared by several events can tell them apart by (`EVENT_WINDOW_OPEN`, ...).
    pub fn define(self) -> String {
        format!("EVENT_{}", source::define_name(self.name()))
    }
}

/// The places a continuous event is drawn at (`u_part`): where the still look leaves room for motion. Ambient's
/// ground lies under everything; the others are anchors in the chrome, `u_rect` their still box. A part the set's
/// program does not draw (`parts` in set.json) shows design v2's still picture there (A-4, `parts::still`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Part {
    /// Ambient: the whole output, under every bar and window (absicht's beam).
    Ground = 0,
    /// Ambient: the map's disc in the right column (absicht's radar sweep).
    Map = 1,
    /// Ambient: the core dot of the mark in the header (absicht's breathing dot).
    Mark = 2,
    /// Ambient: the dot before the headline (absicht's pulse).
    Headline = 3,
    /// Assistant: the ring in the top bar or the Bühne's header.
    RingTop = 4,
    /// Assistant: the ring in the side bar.
    RingSide = 5,
    /// Assistant: the small ring in the Feld pill.
    Feld = 6,
    /// Every other event: one place (the output, a window, the card).
    Whole = 7,
}

impl Part {
    pub const ALL: [Part; 8] =
        [Part::Ground, Part::Map, Part::Mark, Part::Headline, Part::RingTop, Part::RingSide, Part::Feld, Part::Whole];

    /// Its name in set.json's `parts` (and, upper case, the prelude's `PART_*`).
    pub fn name(self) -> &'static str {
        match self {
            Part::Ground => "ground",
            Part::Map => "map",
            Part::Mark => "mark",
            Part::Headline => "headline",
            Part::RingTop => "ring-top",
            Part::RingSide => "ring-side",
            Part::Feld => "feld",
            Part::Whole => "whole",
        }
    }

    /// The continuous event drawn at it (None: `Whole`, every other event's place).
    pub fn event(self) -> Option<Event> {
        match self {
            Part::Ground | Part::Map | Part::Mark | Part::Headline => Some(Event::Ambient),
            Part::RingTop | Part::RingSide | Part::Feld => Some(Event::Assistant),
            Part::Whole => None,
        }
    }
}

/// The assistant's ring state as `u_state` gives it, and its name in the prelude (`STATE_<name>`).
pub fn state(r: crate::desk::Ring) -> (f32, &'static str) {
    use crate::desk::Ring;
    match r {
        Ring::Idle => (0.0, "IDLE"),
        Ring::Listening => (1.0, "LISTEN"),
        Ring::Thinking => (2.0, "THINK"),
        Ring::Working => (3.0, "ACT"),
        Ring::Waiting => (4.0, "WAIT"),
    }
}

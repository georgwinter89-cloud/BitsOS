//! AS-3: the settings page's animation sets (plan/spec/animation-sets.md §4 and §8). The row of `desktop.animset`
//! shows one card per installed set (the runner's `entries`, in folder order): a picture where the runner plays
//! the set's preview, its name and state, the choice by one click, and a "Vorschau" per program of the set. A
//! refused set is greyed with its reason and offers nothing. Pure: the cards, their layout and the list settingsd
//! gets of the usable sets; the app glue is `page_anim_app`, the drawing `page_anim_draw`.

use mcpreg::Json;

use crate::animset::load::Set;
use crate::animset::runner::{Entry, State};
use crate::animset::{Event, first_line, manifest};
use crate::layout::Rect;
use crate::page::{CTL_H, Part, button_w};

/// The setting (settingsd's built-in key).
pub const KEY: &str = crate::animset::KEY;

/// What a card says about its set.
#[derive(Clone, Debug, PartialEq)]
pub enum CardState {
    /// Compiled: it may be chosen and previewed.
    Ready,
    /// Read, not compiled yet (one set a frame after the chosen one).
    Checking,
    /// Not usable: the first line of why.
    Refused(String),
    /// The setting names it, but no folder has it.
    Missing,
}

/// One set as its card shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct SetCard {
    pub id: String,
    /// `name_de`, else the id (a manifest that could not be read has no name).
    pub name: String,
    pub state: CardState,
    /// The setting names it.
    pub chosen: bool,
    /// (program name, its German button text): the events in the spec's order, then the variants.
    pub progs: Vec<(String, String)>,
    /// What its picture plays: None nothing, Some(None) the loop of every event, Some(Some(o)) program `o` once.
    pub playing: Option<Option<usize>>,
    /// Its picture leaves the stand-in window out: the preview is at an event whose set draws the window itself.
    pub window_out: bool,
}

/// The row's cards, and whether Bewegung is off (the preview shows only end pictures then).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sets {
    pub cards: Vec<SetCard>,
    pub still: bool,
}

/// What plays in which page's card (one preview at a time, the runner's).
#[derive(Clone, Debug, PartialEq)]
pub struct Playing {
    pub pid: u32,
    pub id: String,
    /// None: the loop of every event; Some: that program once.
    pub what: Option<String>,
    /// The runner plays it. It starts one frame after it was asked for, so the pictures it cuts from the last frame
    /// show the card as it stands while it plays (no "Vorschau" text over it, the window in its place).
    pub started: bool,
}

/// An event in Georg's words (the buttons' text).
pub fn event_de(e: Event) -> &'static str {
    match e {
        Event::WindowOpen => "Fenster öffnen",
        Event::WindowClose => "Fenster schließen",
        Event::WorkspaceSwitch => "Arbeitsraum wechseln",
        Event::Focus => "Fokus",
        Event::Notice => "Meldung",
        Event::Assistant => "Assistent",
        Event::Ambient => "Hintergrund",
        Event::Boot => "Start",
    }
}

/// Whether the set draws the preview's window itself at event `e` (as on the desktop, where the opening window is
/// held out of the frame, the closed one is gone and the notice card comes in).
pub fn draws_window(e: Event) -> bool {
    matches!(e, Event::WindowOpen | Event::WindowClose | Event::Notice)
}

/// The set's programs as buttons: every event it has in the spec's order, then each variant named by the event it
/// plays as ("Arbeitsraum wechseln (glitch)").
pub fn progs(set: &Set) -> Vec<(String, String)> {
    let events = Event::ALL.iter().filter_map(|e| set.event(*e)).map(|i| &set.progs[i]);
    let variants = set.progs.iter().filter(|p| p.variant);
    events
        .map(|p| (p.name.clone(), event_de(p.event).to_string()))
        .chain(variants.map(|p| (p.name.clone(), format!("{} ({})", event_de(p.event), p.name))))
        .collect()
}

/// The cards of the installed sets (`entries`), the chosen one (`chosen`, the setting) marked, and a card of its own
/// when the setting names a set no folder has; `playing`: the set and program whose preview this page plays.
pub fn cards(entries: &[Entry], chosen: &str, playing: Option<(&str, Option<&str>)>) -> Vec<SetCard> {
    let mut v: Vec<SetCard> = entries
        .iter()
        .map(|e| {
            let (state, progs) = match &e.state {
                State::Ready(s) => (CardState::Ready, progs(s)),
                State::Read(s) => (CardState::Checking, progs(s)),
                State::Refused(why) => (CardState::Refused(first_line(why).to_string()), Vec::new()),
            };
            let plays = playing.filter(|(id, _)| *id == e.id && state == CardState::Ready).map(|(_, what)| match what {
                Some(n) => progs.iter().position(|(p, _)| p == n),
                None => None,
            });
            let name = if e.name_de.is_empty() { e.id.clone() } else { e.name_de.clone() };
            SetCard { id: e.id.clone(), name, state, chosen: e.id == chosen, progs, playing: plays, window_out: false }
        })
        .collect();
    if !chosen.is_empty() && !entries.iter().any(|e| e.id == chosen) {
        let missing = SetCard {
            id: chosen.into(),
            name: chosen.into(),
            state: CardState::Missing,
            chosen: true,
            progs: Vec::new(),
            playing: None,
            window_out: false,
        };
        v.push(missing);
    }
    v
}

/// The line under a card's name: its state in plain words. True: a warning.
pub fn line(c: &SetCard) -> (String, bool) {
    match (&c.state, c.chosen) {
        (CardState::Ready, true) => ("Gewählt: so bewegt sich der Bildschirm jetzt.".into(), false),
        (CardState::Ready, false) => ("Ein Klick auf „Wählen“, und der Bildschirm bewegt sich so.".into(), false),
        (CardState::Checking, _) => ("Wird gerade geprüft …".into(), false),
        (CardState::Refused(why), true) => (format!("Gewählt, aber kaputt: es bewegt sich nichts, bis du ein anderes wählst. {why}"), true),
        (CardState::Refused(why), false) => (format!("Kaputt und nicht benutzbar: {why}"), true),
        (CardState::Missing, _) => ("Gewählt, aber nicht installiert: es bewegt sich nichts, bis du ein anderes wählst.".into(), true),
    }
}

/// The line under the cards at Bewegung aus.
pub const STILL: &str = "Bewegung steht auf Aus: die Vorschau zeigt nur die Endbilder.";
/// The text in a picture no preview plays.
pub const PLAY: &str = "Vorschau: alle Ereignisse";
pub const PLAY_SUB: &str = "Klick spielt sie nacheinander";
/// Over the buttons of the programs.
pub const EACH: &str = "Vorschau einzeln:";
pub const PICK: &str = "Wählen";
pub const PICKED: &str = "Gewählt";

/// The picture's size (16:9; the card is the set's output in the preview) and the room around it.
const PIC_W: i32 = 256;
const PAD: i32 = 12;
const GAP: i32 = 12;
const STILL_H: i32 = 28;
const PICK_W: i32 = 132;
/// From the card's top: the name, the line, the choice, the caption of the programs and their first line.
const PICK_Y: i32 = 64;
const EACH_Y: i32 = PICK_Y + CTL_H + 10;
const BUTTONS_Y: i32 = EACH_Y + 24;
const LINE_GAP: i32 = 8;

/// Where a card's parts lie, `avail` wide from (x, y).
#[derive(Clone, Debug, PartialEq)]
pub struct CardBox {
    pub card: Rect,
    pub pic: Rect,
    /// Name, state line, the caption of the programs (right of the picture).
    pub name: Rect,
    pub line: Rect,
    pub each: Rect,
    pub pick: Rect,
    pub progs: Vec<Rect>,
}

fn pic_w(avail: i32) -> i32 {
    PIC_W.min((avail - 2 * PAD) / 2).max(1)
}

/// One card's boxes.
fn card_box(c: &SetCard, x: i32, y: i32, avail: i32) -> CardBox {
    let pw = pic_w(avail);
    let pic = Rect { x: x + PAD, y: y + PAD, w: pw, h: pw * 9 / 16 };
    let rx = pic.x + pw + 16;
    let rw = (x + avail - PAD - rx).max(1);
    let (mut bx, mut by) = (rx, y + BUTTONS_Y);
    let mut progs = Vec::new();
    for (_, text) in &c.progs {
        let w = button_w(text).min(rw);
        if bx > rx && bx + w > rx + rw {
            (bx, by) = (rx, by + CTL_H + LINE_GAP);
        }
        progs.push(Rect { x: bx, y: by, w, h: CTL_H });
        bx += w + 8;
    }
    let bottom = progs.last().map_or(y + PICK_Y + CTL_H, |b| b.y + b.h).max(pic.y + pic.h);
    CardBox {
        card: Rect { x, y, w: avail, h: bottom + PAD - y },
        pic,
        name: Rect { x: rx, y: y + PAD, w: rw, h: 22 },
        line: Rect { x: rx, y: y + PAD + 24, w: rw, h: 18 },
        each: Rect { x: rx, y: y + EACH_Y, w: rw, h: 18 },
        pick: Rect { x: rx, y: y + PICK_Y, w: PICK_W.min(rw), h: CTL_H },
        progs,
    }
}

/// Every card's boxes, one under the other from (x, y).
pub fn boxes(s: &Sets, x: i32, y: i32, avail: i32) -> Vec<CardBox> {
    let mut at = y;
    s.cards
        .iter()
        .map(|c| {
            let b = card_box(c, x, at, avail);
            at += b.card.h + GAP;
            b
        })
        .collect()
}

/// The height of the cards (and the line at Bewegung aus).
pub fn height(s: &Sets, avail: i32) -> i32 {
    let cards: i32 = boxes(s, 0, 0, avail).iter().map(|b| b.card.h + GAP).sum();
    cards + if s.still { STILL_H } else { 0 }
}

/// Where the line at Bewegung aus stands.
pub fn still_line(s: &Sets, x: i32, y: i32, avail: i32) -> Rect {
    let top = boxes(s, x, y, avail).last().map_or(y, |b| b.card.y + b.card.h + GAP);
    Rect { x, y: top, w: avail, h: STILL_H - 8 }
}

/// What reacts in row `r`'s cards: a usable set's picture (its loop), its choice (unless chosen), each program.
pub fn controls(s: &Sets, r: usize, x: i32, y: i32, avail: i32) -> Vec<(Part, Rect)> {
    let mut v = Vec::new();
    for (k, (c, b)) in s.cards.iter().zip(boxes(s, x, y, avail)).enumerate() {
        if c.state != CardState::Ready {
            continue;
        }
        v.push((Part::SetLoop(r, k), b.pic));
        if !c.chosen {
            v.push((Part::SetPick(r, k), b.pick));
        }
        v.extend(b.progs.iter().enumerate().map(|(o, rect)| (Part::SetPlay(r, k, o), *rect)));
    }
    v
}

/// A row's "Zurücksetzen" (the lists of the search and of the changed keys): at its top right, beside the label,
/// so the cards keep the row's width.
pub fn reset_at(x: i32, y: i32, w: i32, reset_w: i32) -> Rect {
    Rect { x: x + w - 20 - reset_w, y: y + 12, w: reset_w, h: CTL_H }
}

/// The name of a card's part in `ctl hot` (`set-pick=licht`, `set-loop=licht`, `set-play=licht=window-open`).
pub fn part_name(s: &Sets, p: Part) -> String {
    let id = |k: usize| s.cards.get(k).map_or("?", |c| c.id.as_str());
    match p {
        Part::SetPick(_, k) => format!("set-pick={}", id(k)),
        Part::SetLoop(_, k) => format!("set-loop={}", id(k)),
        Part::SetPlay(_, k, o) => {
            let prog = s.cards.get(k).and_then(|c| c.progs.get(o)).map_or("?", |p| p.0.as_str());
            format!("set-play={}={prog}", id(k))
        }
        _ => String::new(),
    }
}

/// settingsd's list of the sets (`choices`): the usable ones with their German names, the refused ones with their
/// reason. None while a set is still being checked (the list says only final verdicts). A refused folder whose
/// name is no set id cannot be named in the setting at all and is left out.
pub fn offer(entries: &[Entry]) -> Option<Json> {
    if entries.iter().any(|e| matches!(e.state, State::Read(_))) {
        return None;
    }
    let ready: Vec<&Entry> = entries.iter().filter(|e| matches!(e.state, State::Ready(_))).collect();
    let refused: Vec<Json> = entries
        .iter()
        .filter_map(|e| match &e.state {
            State::Refused(why) if manifest::id_ok(&e.id) => {
                let reason: String = first_line(why).chars().map(|c| if c.is_control() { ' ' } else { c }).take(animsetid::REASON_MOST).collect();
                let reason = if reason.trim().is_empty() { "kein Grund genannt".to_string() } else { reason };
                Some(Json::obj(vec![("id", Json::str(&e.id)), ("name", Json::str(&e.name_de)), ("reason", Json::str(&reason))]))
            }
            _ => None,
        })
        .collect();
    Some(Json::obj(vec![
        ("op", Json::str("choices")),
        ("key", Json::str(KEY)),
        ("choices", Json::Arr(ready.iter().map(|e| Json::str(&e.id)).collect())),
        ("choices_de", Json::Arr(ready.iter().map(|e| Json::str(&e.name_de)).collect())),
        ("refused", Json::Arr(refused)),
    ]))
}

#[cfg(test)]
#[path = "page_anim_tests.rs"]
mod tests;

//! STB: the sudo password dialog in the installer's overlay ("BitsOS fragt", paint layer `System`): either the
//! first-start page (a new password typed twice, set once through bitsinstall) or a settings page's question
//! for a system setting (the password once, then a root helper makes that one change: `sudo_app`). Only real
//! input types or confirms; injected keys and clicks are ignored and logged. The typed text lives in `Hidden`
//! (wiped when dropped, never shown or logged); the fields show one dot per character.

use smithay::input::keyboard::Keysym;

use crate::canvas::Canvas;
use crate::chrome_draw::font;
use crate::input::Origin;
use crate::install_draw::{BTN, LINE_H, PAD, Press, TITLE_H, button, centred, frame_canvas};
use crate::layout::Rect;
use crate::settings_write::{Hidden, Req};
use crate::text::Weight;
use crate::theme::Theme;

const FIELD_H: i32 = 44;
const LABEL_H: i32 = 20;
const W: i32 = 640;

pub const FIRST_TITLE: &str = "Ein Passwort für sudo festlegen";
pub const FIRST_TEXT: [&str; 3] = [
    "Mit diesem Passwort wirst du root: für Systemeinstellungen und Befehle, die nur root darf.",
    "BitsOS fragt es nur hier, einmal nach dem Update. Claude bekommt es nie.",
    "Du tippst es zweimal; man sieht beim Tippen nur Punkte.",
];
pub const ROOT_TITLE: &str = "Systemeinstellung ändern";
pub const ROOT_TEXT: &str = "Das ändert nur root. Mit deinem sudo-Passwort macht BitsOS genau diese eine Änderung.";
pub const MISMATCH: &str = "Die beiden Eingaben sind verschieden. Bitte noch einmal.";
pub const EMPTY: &str = "Bitte ein Passwort eingeben.";
pub const WRONG: &str = "Das Passwort stimmt nicht.";
/// A field holds 256 bytes (`Hidden::typed`); a key past them is refused with this line, never dropped unseen.
pub const TOO_LONG: &str = "Das Passwort ist zu lang.";
/// The fixed texts (the glyph test checks every character).
#[cfg(test)]
pub const TEXTS: [&str; 13] = [FIRST_TITLE, FIRST_TEXT[0], FIRST_TEXT[1], FIRST_TEXT[2], ROOT_TITLE, ROOT_TEXT, MISMATCH, EMPTY, WRONG, TOO_LONG, "Neues Passwort", "Noch einmal", "Später"];

/// What the dialog is for.
#[derive(Clone, Debug, PartialEq)]
pub enum Purpose {
    First,
    /// The settings page `pid` asked for `req` (on `key`); `what`: the change as the page names it.
    Root { pid: u32, req: Req, key: String, what: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Field(usize),
    Cancel,
    Ok,
}

/// What a key or click did.
#[derive(Debug, PartialEq)]
pub enum PStep {
    Stay(bool),
    Ignored,
    Cancel,
    /// The password to use (for `First`: both fields agreed).
    Submit(Hidden),
}

pub struct PwDialog {
    pub purpose: Purpose,
    pub fields: Vec<Hidden>,
    pub focus: Spot,
    pub hover: Option<Spot>,
    pub error: Option<String>,
    /// A submit is on its way (bitsinstall or sudo answers): no input until it comes back.
    pub busy: bool,
}

impl PwDialog {
    pub fn new(purpose: Purpose) -> PwDialog {
        let n = if purpose == Purpose::First { 2 } else { 1 };
        PwDialog { purpose, fields: (0..n).map(|_| Hidden::typed()).collect(), focus: Spot::Field(0), hover: None, error: None, busy: false }
    }

    fn order(&self) -> Vec<Spot> {
        let mut v: Vec<Spot> = (0..self.fields.len()).map(Spot::Field).collect();
        v.extend([Spot::Cancel, Spot::Ok]);
        v
    }

    /// The fields start over (after a refusal or a mismatch).
    pub fn clear(&mut self, why: &str) {
        for f in &mut self.fields {
            *f = Hidden::typed();
        }
        self.focus = Spot::Field(0);
        self.error = Some(why.to_string());
        self.busy = false;
    }

    fn submit(&mut self) -> PStep {
        if self.fields[0].is_empty() {
            self.error = Some(EMPTY.into());
            return PStep::Stay(true);
        }
        if self.fields.len() == 2 && self.fields[0] != self.fields[1] {
            self.clear(MISMATCH);
            return PStep::Stay(true);
        }
        self.busy = true;
        self.error = None;
        PStep::Submit(self.fields[0].clone())
    }

    pub fn key(&mut self, sym: Keysym, origin: Origin) -> PStep {
        if origin == Origin::Injected {
            return PStep::Ignored;
        }
        if self.busy {
            return PStep::Stay(false);
        }
        let order = self.order();
        let at = order.iter().position(|s| *s == self.focus).unwrap_or(0);
        match sym {
            Keysym::Escape => PStep::Cancel,
            Keysym::Tab | Keysym::Down => {
                self.focus = order[(at + 1) % order.len()];
                PStep::Stay(true)
            }
            Keysym::ISO_Left_Tab | Keysym::Up => {
                self.focus = order[(at + order.len() - 1) % order.len()];
                PStep::Stay(true)
            }
            Keysym::Return | Keysym::KP_Enter => match self.focus {
                Spot::Cancel => PStep::Cancel,
                Spot::Field(i) if i + 1 < self.fields.len() => {
                    self.focus = Spot::Field(i + 1);
                    PStep::Stay(true)
                }
                _ => self.submit(),
            },
            Keysym::BackSpace => match self.focus {
                Spot::Field(i) => {
                    self.fields[i].pop();
                    PStep::Stay(true)
                }
                _ => PStep::Stay(false),
            },
            _ => match (self.focus, sym.key_char()) {
                (Spot::Field(i), Some(c)) if !c.is_control() => {
                    self.error = (!self.fields[i].push(c)).then(|| String::from(TOO_LONG));
                    PStep::Stay(true)
                }
                _ => PStep::Stay(false),
            },
        }
    }

    pub fn click(&mut self, hit: Option<Spot>, origin: Origin) -> PStep {
        if origin == Origin::Injected {
            return PStep::Ignored;
        }
        if self.busy {
            return PStep::Stay(false);
        }
        match hit {
            Some(Spot::Ok) => self.submit(),
            Some(Spot::Cancel) => PStep::Cancel,
            Some(f @ Spot::Field(_)) => {
                self.focus = f;
                PStep::Stay(true)
            }
            None => PStep::Stay(false),
        }
    }

    fn lines(&self) -> Vec<String> {
        match &self.purpose {
            Purpose::First => FIRST_TEXT.iter().map(|s| s.to_string()).collect(),
            Purpose::Root { what, .. } => vec![what.clone(), ROOT_TEXT.to_string()],
        }
    }
}

/// The dialog's box and its parts (logical px).
pub fn parts(full: Rect, d: &PwDialog) -> (Rect, Vec<(Spot, Rect)>) {
    let w = W.min(full.w - 48).max(1);
    let n = d.fields.len() as i32;
    let text = d.lines().len() as i32 * LINE_H;
    let h = 2 * PAD + TITLE_H + 12 + text + 16 + n * (LABEL_H + FIELD_H + 10) + LINE_H + 12 + BTN.1;
    let f = centred(full, w, h);
    let mut y = f.y + PAD + TITLE_H + 12 + text + 16;
    let mut v = Vec::new();
    for i in 0..d.fields.len() {
        v.push((Spot::Field(i), Rect { x: f.x + PAD, y: y + LABEL_H, w: f.w - 2 * PAD, h: FIELD_H }));
        y += LABEL_H + FIELD_H + 10;
    }
    let by = f.y + f.h - PAD - BTN.1;
    v.push((Spot::Cancel, Rect { x: f.x + f.w - PAD - 2 * BTN.0 - 12, y: by, w: BTN.0, h: BTN.1 }));
    v.push((Spot::Ok, Rect { x: f.x + f.w - PAD - BTN.0, y: by, w: BTN.0, h: BTN.1 }));
    (f, v)
}

pub fn hit(full: Rect, d: &PwDialog, x: f64, y: f64) -> Option<Spot> {
    let (_, v) = parts(full, d);
    v.into_iter().find(|(_, r)| r.contains(x, y)).map(|(s, _)| s)
}

/// What is drawn (a change of it draws anew); never the typed text, only its length.
#[derive(Clone, Debug, PartialEq)]
pub struct PwLook {
    pub frame: Rect,
    parts: Vec<(Spot, Rect)>,
    title: String,
    lines: Vec<String>,
    dots: Vec<usize>,
    focus: Spot,
    hover: Option<Spot>,
    error: Option<String>,
    busy: bool,
    first: bool,
    theme: u64,
}

impl PwLook {
    pub fn of(full: Rect, d: &PwDialog, theme: u64) -> PwLook {
        let (frame, parts) = parts(full, d);
        let first = d.purpose == Purpose::First;
        PwLook {
            frame,
            parts,
            title: if first { FIRST_TITLE } else { ROOT_TITLE }.to_string(),
            lines: d.lines(),
            dots: d.fields.iter().map(Hidden::chars).collect(),
            focus: d.focus,
            hover: d.hover,
            error: d.error.clone(),
            busy: d.busy,
            first,
            theme,
        }
    }
}

pub fn draw(l: &PwLook, t: &Theme) -> Canvas {
    let f = l.frame;
    let (mut c, p) = frame_canvas(f, t);
    let band = |y: i32, h: i32| Rect { x: f.x + PAD, y, w: f.w - 2 * PAD, h };
    let mut y = f.y + PAD;
    c.text_fit(&font(t, 22.0, Weight::SemiBold), p.r(band(y, TITLE_H)), &l.title, t.text);
    y += TITLE_H + 12;
    let body = font(t, 15.0, Weight::Regular);
    for line in &l.lines {
        c.text_fit(&body, p.r(band(y, LINE_H)), line, t.text);
        y += LINE_H;
    }
    let label = font(t, 13.0, Weight::Medium);
    let dots = font(t, 20.0, Weight::SemiBold);
    for (spot, r) in &l.parts {
        match spot {
            Spot::Field(i) => {
                let name = if *i == 0 { if l.first { "Neues Passwort" } else { "sudo-Passwort" } } else { "Noch einmal" };
                c.text_fit(&label, p.r(Rect { y: r.y - LABEL_H, h: LABEL_H, ..*r }), name, t.muted);
                let focus = l.focus == *spot;
                c.rrect(p.b(*r), p.v(8.0), t.bg);
                c.rrect_line(p.b(*r), p.v(8.0), p.v(if focus { 2.0 } else { 1.0 }), if focus { t.accent } else { t.line_strong });
                let shown: String = "•".repeat(l.dots.get(*i).copied().unwrap_or(0).min(40));
                c.text_fit(&dots, p.r(Rect { x: r.x + 14, w: r.w - 28, ..*r }), &shown, t.text);
            }
            Spot::Cancel => button(&mut c, &p, t, *r, "Später", Press { focus: l.focus == *spot, hover: l.hover == Some(*spot), live: !l.busy }),
            Spot::Ok => {
                let text = if l.first { "Festlegen" } else { "Ändern" };
                button(&mut c, &p, t, *r, text, Press { focus: l.focus == *spot, hover: l.hover == Some(*spot), live: !l.busy });
            }
        }
    }
    if let Some(e) = &l.error {
        let ey = l.parts.iter().filter(|(s, _)| matches!(s, Spot::Field(_))).map(|(_, r)| r.y + r.h + 6).max().unwrap_or(y);
        c.text_fit(&font(t, 14.0, Weight::Medium), p.r(band(ey, LINE_H)), e, t.warm);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(d: &mut PwDialog, s: &str, o: Origin) -> Vec<PStep> {
        s.chars().map(|c| d.key(Keysym::from(c as u32), o)).collect()
    }

    /// Injected keys and clicks neither type, confirm nor cancel; real Enter moves on, and two passwords that differ start over with a line.
    #[test]
    fn only_real_keys_type_and_confirm() {
        let mut d = PwDialog::new(Purpose::First);
        assert!(typed(&mut d, "geheim", Origin::Injected).iter().all(|s| *s == PStep::Ignored));
        assert_eq!(d.key(Keysym::Return, Origin::Injected), PStep::Ignored);
        assert_eq!(d.click(Some(Spot::Ok), Origin::Injected), PStep::Ignored);
        assert_eq!(d.key(Keysym::Escape, Origin::Injected), PStep::Ignored, "not even cancelled by a program");
        assert!(d.fields.iter().all(Hidden::is_empty), "nothing injected was typed");
        typed(&mut d, "geheim", Origin::Physical);
        assert_eq!(d.key(Keysym::Return, Origin::Physical), PStep::Stay(true), "Enter in the first field goes to the second");
        assert_eq!(d.focus, Spot::Field(1));
        typed(&mut d, "geheiM", Origin::Physical);
        assert_eq!(d.key(Keysym::Return, Origin::Physical), PStep::Stay(true));
        assert_eq!(d.error.as_deref(), Some(MISMATCH));
        assert!(d.fields.iter().all(Hidden::is_empty) && d.focus == Spot::Field(0), "a mismatch starts over");
        assert_eq!(d.key(Keysym::Return, Origin::Physical), PStep::Stay(true));
        assert_eq!(d.click(Some(Spot::Ok), Origin::Physical), PStep::Stay(true));
        assert_eq!(d.error.as_deref(), Some(EMPTY));
        assert_eq!(d.click(Some(Spot::Field(0)), Origin::Physical), PStep::Stay(true));
        typed(&mut d, "geheim", Origin::Physical);
        d.key(Keysym::Tab, Origin::Physical);
        typed(&mut d, "geheimx", Origin::Physical);
        d.key(Keysym::BackSpace, Origin::Physical);
        match d.click(Some(Spot::Ok), Origin::Physical) {
            PStep::Submit(p) => assert_eq!(p.secret(), "geheim"),
            other => panic!("{other:?}"),
        }
        assert!(d.busy && d.key(Keysym::Escape, Origin::Physical) == PStep::Stay(false), "nothing while the answer is on its way");
    }

    /// A key past the 256 characters a field holds is refused with the too-long line, never cut off silently.
    #[test]
    fn a_password_past_the_room_is_said_not_cut() {
        let mut d = PwDialog::new(Purpose::First);
        typed(&mut d, &"a".repeat(256), Origin::Physical);
        assert_eq!((d.fields[0].chars(), d.error.as_deref()), (256, None));
        typed(&mut d, "b", Origin::Physical);
        assert_eq!((d.fields[0].chars(), d.error.as_deref()), (256, Some(TOO_LONG)), "the key is refused with a line");
        d.key(Keysym::BackSpace, Origin::Physical);
        typed(&mut d, "c", Origin::Physical);
        assert_eq!((d.fields[0].chars(), d.error.as_deref()), (256, None));
    }

    /// The dialog draws and prints only the length of what was typed, never a character of it; Esc cancels.
    #[test]
    fn the_password_is_never_drawn_or_printed() {
        let mut d = PwDialog::new(Purpose::Root { pid: 7, req: Req::UNDO, key: "kernel.console_log".into(), what: "x".into() });
        assert_eq!(d.fields.len(), 1);
        typed(&mut d, "streng geheim", Origin::Physical);
        let look = PwLook::of(Rect { x: 0, y: 0, w: 2048, h: 1152 }, &d, 1);
        let shown = format!("{look:?} {:?}", d.fields);
        assert!(!shown.contains("streng") && shown.contains("13"), "{shown}");
        assert_eq!(d.key(Keysym::Escape, Origin::Physical), PStep::Cancel);
    }

    /// Every field and button lies inside the dialog's box at every screen size, and a click on it hits that part.
    #[test]
    fn the_parts_lie_inside_the_box_and_answer_clicks() {
        for full in [Rect { x: 0, y: 0, w: 2048, h: 1152 }, Rect { x: 0, y: 0, w: 1280, h: 720 }] {
            for d in [PwDialog::new(Purpose::First), PwDialog::new(Purpose::Root { pid: 1, req: Req::UNDO, key: "k".into(), what: "w".into() })] {
                let (f, v) = parts(full, &d);
                assert!(f.y + f.h <= full.h && f.x >= 0 && f.x + f.w <= full.w, "{full:?}");
                for (spot, r) in v {
                    assert!(r.x >= f.x && r.x + r.w <= f.x + f.w && r.y >= f.y && r.y + r.h <= f.y + f.h, "{spot:?}");
                    assert_eq!(hit(full, &d, (r.x + 3) as f64, (r.y + 3) as f64), Some(spot));
                }
            }
        }
    }

    /// Every text of the sudo dialogs has its glyphs in the font.
    #[test]
    fn texts_have_glyphs() {
        for t in TEXTS {
            assert!(t.chars().all(crate::text::Font::has), "{t}");
        }
        assert!("•".chars().all(crate::text::Font::has));
    }
}

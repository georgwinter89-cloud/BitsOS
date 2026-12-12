//! Wave 60: what floats over the file view (design px): the menus (Ordner.dc.html's context menu, 300 wide, and
//! its submenu, 280 wide, beside the entry that opened it), the copy window (Kopieren.dc.html, 720 wide) with its
//! note card at the board's distance under it, and the properties panel in the same style. Menus are kept inside the content; a submenu
//! opens to the left when there is no room on the right, as Explorer's do.

use crate::files_layout::{Metrics, R};
use crate::files_layout_pick::PickBox;
use crate::files_look::{Btn, CardLook, CopyLook, Hit, Look, MenuLook, PickLook};
use crate::text::{Family, Weight};

pub const MENU_PAD: f32 = 8.0;
pub const ENTRY_H: f32 = 34.0;
pub const SEP_H: f32 = 9.0;
const ENTRY_GAP: f32 = 2.0;
pub const COPY_W: f32 = 720.0;
pub const PROPS_W: f32 = 520.0;
pub const BUTTON_H: f32 = 44.0;
pub const CHOICE_H: f32 = 68.0;
const PAD_Y: f32 = 28.0;
const PAD_X: f32 = 32.0;
const STACK: f32 = 18.0;
/// Kopieren.dc.html: the note's top 868 under the copy window's 250, which this layout makes 539 high there.
pub const NOTE_GAP: f32 = 868.0 - 250.0 - 539.0;
/// Kopieren.dc.html: the note's bottom (868 + its two lines, 64) over the window's bottom 1004 less the status line.
pub const NOTE_ABOVE_STATUS: f32 = 1004.0 - crate::files_layout::STATUS_H - (868.0 + 64.0);

pub struct MenuBox {
    pub r: R,
    /// Each entry's place (separators too).
    pub entries: Vec<R>,
}

pub struct CopyBox {
    pub r: R,
    pub title: R,
    pub from_to: R,
    pub bar: R,
    pub figures: R,
    pub sep: Option<R>,
    pub question: Option<R>,
    pub compare: Option<(R, R)>,
    pub choices: Vec<R>,
    pub for_all: Option<R>,
    pub lines: Vec<R>,
    pub buttons: Vec<(Btn, R)>,
}

pub struct PropsBox {
    pub r: R,
    pub head: R,
    pub rows: Vec<R>,
    pub close: R,
}

#[derive(Default)]
pub struct Floats {
    pub menus: Vec<MenuBox>,
    pub copy: Option<CopyBox>,
    pub note: Option<(R, Vec<String>)>,
    pub props: Option<PropsBox>,
    /// Wave 63: "Anderes Programm wählen …" (files_layout_pick), over everything else: it is modal.
    pub pick: Option<PickBox>,
}

pub fn floats(look: &Look, m: &Metrics, w: f32, h: f32) -> Floats {
    let all = Shared { menus: &look.menus, note: look.note.as_deref(), props: look.props.as_ref(), pick: look.pick.as_ref() };
    parts(all, look.copy.as_ref(), m, (w, h, crate::files_layout::STATUS_H))
}

/// What floats alike in both looks.
pub struct Shared<'a> {
    pub menus: &'a [MenuLook],
    pub note: Option<&'a str>,
    pub props: Option<&'a CardLook>,
    pub pick: Option<&'a PickLook>,
}

/// The floats of their parts in a content of `w` x `h` with a status line `bottom` high: the BitsOS look has the
/// menus, the note, the properties and "Anderes Programm wählen …" alike and its own copy card instead of the copy
/// window (files_bits_layout).
pub fn parts(all: Shared, copy: Option<&CopyLook>, m: &Metrics, (w, h, bottom): (f32, f32, f32)) -> Floats {
    let Shared { menus: looks, note, props, pick } = all;
    let mut menus: Vec<MenuBox> = Vec::new();
    for (level, menu) in looks.iter().enumerate() {
        let at = match (level, menus.last(), looks.first()) {
            (0, _, _) => (menu.x, menu.y),
            (_, Some(parent), Some(pm)) => {
                let open = pm.entries.iter().position(|e| e.open).and_then(|i| parent.entries.get(i)).copied().unwrap_or(parent.r);
                let right = parent.r.right() + 8.0;
                let x = if right + menu.w <= w { right } else { parent.r.x - 8.0 - menu.w };
                (x, open.y - MENU_PAD)
            }
            _ => (menu.x, menu.y),
        };
        menus.push(menu_box(menu, at, w, h));
    }
    let note = note.map(|n| note_lines(n, m, w));
    let copy = copy.map(|c| copy_box(c, m, w, h, note.as_ref().map(|(_, nh)| *nh)));
    let note = note.map(|(lines, nh)| note_box(lines, nh, (w, h - bottom), copy.as_ref().map(|c| c.r)));
    let props = props.map(|p| props_box(p.rows.len(), w, h));
    let pick = pick.map(|p| crate::files_layout_pick::pick_box(p, m, w, h));
    Floats { menus, copy, note, props, pick }
}

fn menu_box(menu: &MenuLook, (x, y): (f32, f32), w: f32, h: f32) -> MenuBox {
    let mut cy = MENU_PAD;
    let mut rel = Vec::new();
    for (i, e) in menu.entries.iter().enumerate() {
        if i > 0 {
            cy += ENTRY_GAP;
        }
        let eh = if e.text.is_some() { ENTRY_H } else { SEP_H };
        rel.push((cy, eh));
        cy += eh;
    }
    let mh = cy + MENU_PAD;
    // Below and right of the pointer, moved back inside the content (above the pointer when there is no room).
    let x = x.min(w - menu.w - 4.0).max(4.0);
    let y = if y + mh > h - 4.0 && y - mh >= 4.0 { y - mh } else { y.min(h - mh - 4.0).max(4.0) };
    let r = R::new(x, y, menu.w, mh);
    let entries = rel.into_iter().map(|(ey, eh)| R::new(x + MENU_PAD, y + ey, menu.w - 2.0 * MENU_PAD, eh)).collect();
    MenuBox { r, entries }
}

/// The copy window: title 28, from/to 20, the bar with its figures 34, then the question (a line, the compare
/// cards, the choices 68 each, the "for all" row) or the result lines, then the buttons; 18 between, padding 28/32.
/// Alone it is centred; with a note (`note`: its height) the two stand as the board has them: the note above the
/// status line, the copy window over it.
fn copy_box(c: &CopyLook, m: &Metrics, w: f32, h: f32, note: Option<f32>) -> CopyBox {
    let cw = COPY_W.min(w - 32.0).max(0.0);
    let iw = cw - 2.0 * PAD_X;
    let mut y = PAD_Y;
    let at = |hh: f32, y: &mut f32| {
        let r = (*y, hh);
        *y += hh + STACK;
        r
    };
    let title = at(28.0, &mut y);
    let from_to = at(20.0, &mut y);
    let bar = at(34.0, &mut y);
    let mut sep = None;
    let mut question = None;
    let mut compare = None;
    let mut choices = Vec::new();
    let mut lines = Vec::new();
    if let Some(q) = &c.question {
        sep = Some(at(1.0, &mut y));
        question = Some(at(24.0, &mut y));
        if let Some((a, _)) = &q.compare {
            compare = Some(at(24.0 + 28.0 + a.rows.len() as f32 * 20.0, &mut y));
        }
        for i in 0..q.choices.len() {
            choices.push((y, CHOICE_H));
            y += CHOICE_H + if i + 1 < q.choices.len() { 10.0 } else { STACK };
        }
    } else {
        for _ in &c.lines {
            lines.push((y, 20.0));
            y += 20.0 + 4.0;
        }
        if !c.lines.is_empty() {
            y += STACK - 4.0;
        }
    }
    let row = (y, BUTTON_H);
    let ch = y + BUTTON_H + PAD_Y;
    let y0 = match note {
        Some(nh) => h - crate::files_layout::STATUS_H - NOTE_ABOVE_STATUS - nh - NOTE_GAP - ch,
        None => (h - ch) / 2.0,
    };
    let (x0, y0) = ((w - cw) / 2.0, y0.max(16.0));
    let r_of = |(ry, rh): (f32, f32)| R::new(x0 + PAD_X, y0 + ry, iw, rh);
    let f = m.font(Family::Ui, 14.0, Weight::SemiBold);
    let mut bx = x0 + cw - PAD_X;
    let mut buttons = Vec::new();
    for (b, text) in c.buttons.iter().rev() {
        let bw = m.width(&f, text) + 40.0;
        bx -= bw;
        buttons.push((*b, R::new(bx, y0 + row.0, bw, BUTTON_H)));
        bx -= 10.0;
    }
    buttons.reverse();
    let for_all = c.question.as_ref().map(|_| {
        let lf = m.font(Family::Ui, 14.0, Weight::Regular);
        R::new(x0 + PAD_X, y0 + row.0 + (BUTTON_H - 20.0) / 2.0, 18.0 + 10.0 + m.width(&lf, crate::files_text::FOR_ALL), 20.0)
    });
    let compare = compare.map(|rr| {
        let r = r_of(rr);
        let half = (r.w - 12.0) / 2.0;
        (R::new(r.x, r.y, half, r.h), R::new(r.x + half + 12.0, r.y, half, r.h))
    });
    CopyBox {
        r: R::new(x0, y0, cw, ch),
        title: r_of(title),
        from_to: r_of(from_to),
        bar: { let b = r_of(bar); R::new(b.x, b.y, b.w, 10.0) },
        figures: { let b = r_of(bar); R::new(b.x, b.y + 18.0, b.w, 16.0) },
        sep: sep.map(r_of),
        question: question.map(r_of),
        compare,
        choices: choices.into_iter().map(r_of).collect(),
        for_all,
        lines: lines.into_iter().map(r_of).collect(),
        buttons,
    }
}

fn note_width(w: f32) -> f32 {
    COPY_W.min(w - 32.0).max(0.0)
}

/// The note card's lines (720 wide, padding 12/16) and its height.
fn note_lines(text: &str, m: &Metrics, w: f32) -> (Vec<String>, f32) {
    let f = m.font(Family::Ui, 13.0, Weight::Regular);
    let tw = note_width(w) - 32.0 - 16.0 - 12.0;
    let lines = crate::chrome_draw::wrap(&f, text, (tw * m.geo.board as f32) as i32);
    let nh = 24.0 + 20.0 * lines.len().max(1) as f32;
    (lines, nh)
}

/// The note card's place: the board's gap under the copy window (above the status line as the board has it, lower
/// only where the window is too low for both), else above the status line.
fn note_box(lines: Vec<String>, nh: f32, (w, above): (f32, f32), copy: Option<R>) -> (R, Vec<String>) {
    let nw = note_width(w);
    let y = match copy {
        Some(c) => c.bottom() + NOTE_GAP,
        None => above - 16.0 - nh,
    };
    (R::new((w - nw) / 2.0, y, nw, nh), lines)
}

/// The properties: the head (icon 40, title, the line under it) 48, the rows 24 each, "Schließen".
fn props_box(rows: usize, w: f32, h: f32) -> PropsBox {
    let pw = PROPS_W.min(w - 32.0).max(0.0);
    let ph = PAD_Y + 48.0 + STACK + rows as f32 * 24.0 + STACK + BUTTON_H + PAD_Y;
    let (x, y) = ((w - pw) / 2.0, ((h - ph) / 2.0).max(16.0));
    let head = R::new(x + PAD_X, y + PAD_Y, pw - 2.0 * PAD_X, 48.0);
    let rows = (0..rows).map(|i| R::new(head.x, head.bottom() + STACK + i as f32 * 24.0, head.w, 24.0)).collect();
    let close = R::new(x + pw - PAD_X - 128.0, y + ph - PAD_Y - BUTTON_H, 128.0, BUTTON_H);
    PropsBox { r: R::new(x, y, pw, ph), head, rows, close }
}

impl Floats {
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(p) = &self.pick {
            return Some(p.hit(x, y));
        }
        for (level, m) in self.menus.iter().enumerate().rev() {
            if m.r.contains(x, y) {
                return Some(m.entries.iter().position(|e| e.contains(x, y)).map_or(Hit::Panel, |i| Hit::Menu(level, i)));
            }
        }
        if let Some(p) = &self.props
            && p.r.contains(x, y)
        {
            return Some(if p.close.contains(x, y) { Hit::PropsClose } else { Hit::Panel });
        }
        if let Some(c) = &self.copy
            && c.r.contains(x, y)
        {
            if let Some((b, _)) = c.buttons.iter().find(|(_, r)| r.contains(x, y)) {
                return Some(Hit::Button(*b));
            }
            if let Some(i) = c.choices.iter().position(|r| r.contains(x, y)) {
                return Some(Hit::Choice(i));
            }
            if c.for_all.is_some_and(|r| r.contains(x, y)) {
                return Some(Hit::ForAll);
            }
            return Some(Hit::Panel);
        }
        self.note.as_ref().filter(|(r, _)| r.contains(x, y)).map(|_| Hit::Panel)
    }
}

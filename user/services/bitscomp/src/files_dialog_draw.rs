//! Wave 62: the file dialog's foot drawn in the look's tokens (no board has a dialog: each control is drawn as the
//! nearest one the look has, files_dialog_layout names them): the labels as the view's muted text, the name field
//! as the search field (panel, radius 12, the accent border while it has the keys), a list as a field with the
//! command bar's chevron, a check box as an 18 px box with the menus' check, Abbrechen as the copy window's
//! buttons and the primary button in the accent as the green "Neu" of the command bar. The open list and the
//! replace question float over the dialog as the view's menus and its copy window do.

use crate::canvas::Canvas;
use crate::files_dialog_layout::Foot;
use crate::files_dialog_look::{DHit, DialogLook};
use crate::files_draw::Ink;
use crate::files_icons::Shape;
use crate::files_layout::{Metrics, R};
use crate::files_look::{Btn, CopyLook, Hit, MenuLook};
use crate::files_render::{Panel, Window};
use crate::layout::Rect;
use crate::render::{CompElement, CompRenderer};
use crate::state::App;
use crate::text::{Family, Weight};
use crate::theme::Theme;

const RADIUS: f32 = 12.0;
const BUTTON_RADIUS: f32 = 14.0;

/// The foot (from design y `oy` down) at `w` x `h` physical px.
pub fn foot(look: &DialogLook, f: &Foot, t: &Theme, m: &Metrics, oy: f32, (w, h): (i32, i32)) -> Canvas {
    let mut c = Canvas::new(w, h);
    c.clear(t.bg);
    let mut ink = Ink::new(&mut c, t, m, (0.0, oy));
    let hover = look.hover;
    ink.hline(0.0, f.r.y, f.r.w, t.line);
    let label = m.font(Family::Ui, 14.0, Weight::Regular);
    ink.text(&label, f.name_label, &look.name.0, t.muted);
    let nr = f.name;
    ink.fill(nr, RADIUS, t.panel);
    ink.border(nr, RADIUS, if look.name.1.focused { t.accent } else { t.line });
    ink.field(&label, R::new(nr.x + 14.0, nr.y, nr.w - 28.0, nr.h), &look.name.1, t.text);
    if let (Some((lt, shown)), Some(fr)) = (&look.filter, f.filter) {
        if let Some(lr) = f.filter_label {
            ink.text(&label, lr, lt, t.muted);
        }
        list(&mut ink, fr, shown, hover == Some(DHit::Filter));
    }
    for (i, lr, cr) in &f.choices {
        let Some(ch) = look.choices.get(*i) else { continue };
        match ch.check {
            Some(on) => {
                let b = R::new(cr.x, cr.y + (cr.h - 18.0) / 2.0, 18.0, 18.0);
                ink.fill(b, 4.0, if on { t.accent } else { t.panel });
                ink.border(b, 4.0, if on { t.accent } else { t.line_strong });
                if on {
                    ink.icon(Shape::Check, b.x, b.y, 18.0, 2.0, t.on_accent);
                }
                ink.text(&label, R::new(b.right() + 10.0, cr.y, cr.w - 28.0, cr.h), &ch.label, t.text);
            }
            None => {
                ink.text(&label, *lr, &ch.label, t.muted);
                list(&mut ink, *cr, &ch.value, hover == Some(DHit::Choice(*i)));
            }
        }
    }
    let bf = m.font(Family::Ui, 14.0, Weight::SemiBold);
    if f.accept.w > 0.0 {
        let (on, a) = (look.accept.1, f.accept);
        ink.fill(a, BUTTON_RADIUS, if on { t.accent } else { t.panel2 });
        ink.text_mid(&bf, a, &look.accept.0, if on { t.on_accent } else { t.line_strong });
    }
    if f.cancel.w > 0.0 {
        if hover == Some(DHit::Cancel) {
            ink.fill(f.cancel, BUTTON_RADIUS, t.panel);
        }
        ink.border(f.cancel, BUTTON_RADIUS, t.line_strong);
        ink.text_mid(&bf, f.cancel, &look.cancel, t.text);
    }
    c
}

/// A list's closed control: the option shown and the chevron.
fn list(ink: &mut Ink, r: R, shown: &str, hover: bool) {
    let t = ink.t;
    ink.fill(r, RADIUS, if hover { t.panel } else { t.panel2 });
    ink.border(r, RADIUS, t.line);
    let f = ink.font(Family::Ui, 14.0, Weight::Regular);
    ink.text(&f, R::new(r.x + 14.0, r.y, r.w - 48.0, r.h), shown, t.text);
    ink.icon(Shape::Chevron, r.right() - 14.0 - 10.0, r.y + (r.h - 10.0) / 2.0, 10.0, 3.8, t.muted);
}

/// The dialog's panels: the open list (as the view's menus) and the question (as its copy window).
#[derive(Clone, Debug, PartialEq)]
pub enum DFloat {
    List(MenuLook, Option<Hit>),
    Ask(Box<CopyLook>, Option<Hit>),
}

/// The effect names of the two panels (each window's own by its pid).
pub const NAMES: [&str; 2] = ["files.dialog.list", "files.dialog.ask"];

impl App {
    /// File dialog `pid`'s foot and panels in its content `c` (logical px), under the view's `view_h` logical px;
    /// topmost first, as `files_compose` puts them.
    pub(crate) fn files_dialog_elements<R2: CompRenderer>(&mut self, renderer: &mut R2, pid: u32, c: Rect, view_h: i32, look: Box<DialogLook>) -> Vec<CompElement<R2>> {
        let t = self.theme.clone();
        let m = Metrics::new(&look.geo);
        let f = crate::files_dialog_layout::layout(&look, &m);
        let oy = view_h as f32 * m.per_logical();
        let cf = Rect { x: c.x, y: c.y + view_h, w: c.w, h: (c.h - view_h).max(0) };
        // The panels lie in the window's frame; `files_compose` places them from the foot's top.
        let shifted = |r: R| R::new(r.x, r.y - oy, r.w, r.h);
        let hover = look.hover;
        let mut panels = Vec::new();
        if let (Some(q), Some(b)) = (&look.ask, &f.floats.copy) {
            let hv = match hover {
                Some(DHit::Yes) => Some(Hit::Button(Btn::Yes)),
                Some(DHit::No) => Some(Hit::Button(Btn::No)),
                _ => None,
            };
            panels.push(Panel { slot: 1, name: NAMES[1], what: DFloat::Ask(Box::new(q.clone()), hv), r: shifted(b.r), radius: 22.0, hud: true, glow: true, glass: false });
        }
        if let (Some((_, ml)), Some(b)) = (&look.drop, f.floats.menus.first()) {
            let hv = match hover {
                Some(DHit::Entry(i)) => Some(Hit::Menu(0, i)),
                _ => None,
            };
            panels.push(Panel { slot: 0, name: NAMES[0], what: DFloat::List(ml.clone(), hv), r: shifted(b.r), radius: 14.0, hud: true, glow: false, glass: false });
        }
        let dim = look.ask.is_some();
        let win = Window { pid, c: cf, m: &m, panels, main: look, dim };
        self.files_compose(
            renderer,
            win,
            |i| &mut i.dialog,
            |what, _| match what {
                DFloat::List(ml, hv) => crate::files_draw_float::menu(ml, &f.floats.menus[0], 0, *hv, &t, &m),
                DFloat::Ask(q, hv) => crate::files_draw_float::copy(q, f.floats.copy.as_ref().expect("question laid out"), *hv, &Default::default(), &t, &m),
            },
            |main, size| foot(main, &f, &t, &m, oy, size),
        )
    }
}

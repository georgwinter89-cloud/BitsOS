//! Wave 61: a BitsOS look's window elements, put together as the Windows look's (files_render::files_compose):
//! each floating panel's image over its glass and shadows (the submenu, the menu, the properties, the copy card,
//! the note, the path's completion), then the window's content image, dimmed while the card asks. The panels
//! differ from the Windows look's (the card for its copy window, the completion), so their list is this look's
//! own; the drawing of the menus, the properties and the note is the Windows look's (files_draw_float).

use crate::files_bits_layout::{Layout, layout};
use crate::files_bits_look::{BitsHit, BitsLook, CopyCard};
use crate::files_draw_float as fl;
use crate::files_layout::Metrics;
use crate::files_look::{CardLook, Hit, MenuLook, PickLook};
use crate::files_render::{NAMES, NOTE, Panel, Window, pick_panel};
use crate::library::Icon;
use crate::layout::Rect;
use crate::render::{CompElement, CompRenderer};
use crate::state::App;

/// One floating panel of this look and what it shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Float {
    Menu(usize, MenuLook, Option<Hit>),
    Props(CardLook, Option<Hit>),
    Card(Box<CopyCard>, Option<Hit>),
    Note(Vec<String>),
    Complete(Vec<String>, Option<usize>, Option<Hit>),
    /// Wave 63: "Anderes Programm wählen …" with its rows' icons.
    Pick(Box<PickLook>, Option<Hit>, Vec<Icon>),
}

/// The completion's slot and effect name, after the Windows look's five (files_render::NAMES).
const COMPLETE: usize = 5;
const COMPLETE_NAME: &str = "files.complete";

fn is_float(h: Hit) -> bool {
    matches!(
        h,
        Hit::Menu(..)
            | Hit::Choice(_)
            | Hit::ForAll
            | Hit::Button(_)
            | Hit::PropsClose
            | Hit::Panel
            | Hit::Bits(BitsHit::Complete(_))
            | Hit::Pick(_)
    )
}

/// The look without what floats (the content image's key).
fn main_part(l: &BitsLook) -> BitsLook {
    BitsLook {
        menus: Vec::new(),
        props: None,
        card: None,
        note: None,
        complete: None,
        pick: None,
        hover: l.hover.filter(|h| !is_float(*h)),
        ..l.clone()
    }
}

/// The floating panels topmost first. The card has no brackets and no glow (Geteilt.dc.html), unlike the Windows
/// look's copy window.
fn floats(l: &BitsLook, lay: &Layout, icons: Vec<Icon>) -> Vec<Panel<Float>> {
    let hover = l.hover;
    let mut out = Vec::new();
    if let (Some(p), Some(b)) = (&l.pick, &lay.floats.pick) {
        let hv = hover.filter(|h| matches!(h, Hit::Pick(_)));
        out.push(Panel { radius: 14.0, hud: false, glow: false, ..pick_panel(Float::Pick(Box::new(p.clone()), hv, icons), b.r) });
    }
    let panel = |slot: usize, what, r, radius, hud| {
        let name = if slot == COMPLETE { COMPLETE_NAME } else { NAMES[slot] };
        Panel { slot, name, what, r, radius, hud, glow: false, glass: slot == NOTE }
    };
    if let (Some((rows, hl)), Some(b)) = (&l.complete, &lay.complete) {
        let hv = hover.filter(|h| matches!(h, Hit::Bits(BitsHit::Complete(_))));
        out.push(panel(COMPLETE, Float::Complete(rows.clone(), *hl, hv), b.0, 12.0, false));
    }
    for (level, (m, b)) in l.menus.iter().zip(&lay.floats.menus).enumerate().rev() {
        let hv = hover.filter(|h| matches!(h, Hit::Menu(lv, _) if *lv == level));
        out.push(panel(if level == 1 { 0 } else { 1 }, Float::Menu(level, m.clone(), hv), b.r, 14.0, level == 0));
    }
    if let (Some(p), Some(b)) = (&l.props, &lay.floats.props) {
        out.push(panel(2, Float::Props(p.clone(), hover.filter(|h| *h == Hit::PropsClose)), b.r, 22.0, true));
    }
    if let (Some(c), Some(b)) = (&l.card, &lay.card) {
        let hv = hover.filter(|h| matches!(h, Hit::Choice(_) | Hit::ForAll | Hit::Button(_)));
        out.push(panel(3, Float::Card(Box::new(c.clone()), hv), b.r, 14.0, false));
    }
    if let Some((r, lines)) = &lay.floats.note {
        out.push(panel(NOTE, Float::Note(lines.clone()), *r, 14.0, false));
    }
    out
}

impl App {
    /// File view `pid`'s window content at `c` (logical px) in the BitsOS look.
    pub fn files_bits_elements<R2: CompRenderer>(
        &mut self,
        renderer: &mut R2,
        pid: u32,
        c: Rect,
        look: Box<BitsLook>,
    ) -> Vec<CompElement<R2>> {
        let t = self.theme.clone();
        let m = Metrics::new(&look.geo);
        let lay = layout(&look, &m);
        let icons = self.pick_icons(look.pick.as_ref());
        let pics = self.files_pics(pid);
        let win = Window { pid, c, m: &m, panels: floats(&look, &lay, icons), main: Box::new(main_part(&look)), dim: look.dim };
        self.files_compose(
            renderer,
            win,
            |i| &mut i.bits,
            |f, r| match f {
                Float::Menu(level, ml, hv) => fl::menu(ml, &lay.floats.menus[*level], *level, *hv, &t, &m),
                Float::Props(cl, hv) => fl::props(cl, lay.floats.props.as_ref().expect("props laid out"), *hv, &t, &m),
                Float::Card(cl, hv) => {
                    crate::files_bits_draw_float::card(cl, lay.card.as_ref().expect("card laid out"), *hv, &pics, &t, &m)
                }
                Float::Note(lines) => fl::note(lines, r, &t, &m),
                Float::Complete(rows, hl, hv) => crate::files_bits_draw_float::complete(
                    rows,
                    *hl,
                    lay.complete.as_ref().expect("completion laid out"),
                    *hv,
                    &t,
                    &m,
                ),
                Float::Pick(pl, hv, icons) => crate::files_bits_draw_float::pick(pl, lay.floats.pick.as_ref().expect("pick laid out"), *hv, icons, &t, &m),
            },
            |main, size| crate::files_bits_draw::draw(main, &lay, &t, &m, &pics, size),
        )
    }
}

//! Wave 61: where everything of the BitsOS look lies, after Georg's approved draft (plan/spec/dateiansicht-bitsos/
//! project, boards of 1920x1080 design px with the window's content 1600x856 under bitscomp's 44 px header, as the
//! Windows look maps its boards). One pure function of the look and the drawing numbers, used by the process to
//! hit-test and by the compositor to draw, so both agree; `areas` alone (no text measured) gives the panes' grids
//! to the view's scrolling and keys.

use crate::files_bits_layout_float::{Card, card, complete};
use crate::files_bits_layout_panes::{PaneBox, Shape, pane};
use crate::files_bits_look::{BitsHit, BitsLook, Left};
use crate::files_layout::{Metrics, R};
use crate::files_layout_float::{Floats, parts};
use crate::files_look::{Hit, Mode};
use crate::text::{Family, Weight};

/// The tool row: 58 with the address (Main, Baum), 52 in the split view (Geteilt, whose panes have their crumbs).
pub const BAR_H: f32 = 58.0;
pub const BAR_SPLIT_H: f32 = 52.0;
pub const STATUS_H: f32 = 38.0;
pub const FOOT_H: f32 = 30.0;
pub const PLACES_W: f32 = 256.0;
pub const PLACES_SPLIT_W: f32 = 220.0;
pub const TREE_W: f32 = 300.0;
pub const INFO_W: f32 = 300.0;
const PAD: f32 = 12.0;
const GAP: f32 = 4.0;
const TOOL_H: f32 = 36.0;
const ROUND_W: f32 = 40.0;
pub(crate) const FIELD_H: f32 = 40.0;
const SWITCH_W: f32 = 120.0;
const PLACE_H: f32 = 32.0;
const DEVICE_H: f32 = 70.0;
const TREE_ROW: f32 = 28.0;
/// The tree's rows lie one apart: the pitch the wheel steps by too.
pub const TREE_STEP: f32 = TREE_ROW + 1.0;
const SLIDER_W: f32 = 120.0;

/// Which parts show, as the look and the view both know them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flags {
    pub split: bool,
    pub left: Side,
    pub info: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    None,
    Places,
    Tree,
}

/// The window's big parts at `w` x `h` design px.
#[derive(Clone, Debug, PartialEq)]
pub struct Areas {
    pub bar: R,
    pub left: Option<R>,
    pub panes: Vec<R>,
    pub info: Option<R>,
    /// The status line (alone) or the split view's hint line.
    pub status: Option<R>,
    pub foot: Option<R>,
    /// Between the bar and the bottom line (the copy card's corner is this one's).
    pub body: R,
}

pub fn areas(w: f32, h: f32, f: Flags) -> Areas {
    let bar = R::new(0.0, 0.0, w, if f.split { BAR_SPLIT_H } else { BAR_H });
    let (status, foot) = if f.split {
        (None, Some(R::new(0.0, h - FOOT_H, w, FOOT_H)))
    } else {
        (Some(R::new(0.0, h - STATUS_H, w, STATUS_H)), None)
    };
    let bottom = status.or(foot).map_or(h, |r| r.y);
    let body = R::new(0.0, bar.bottom(), w, bottom - bar.bottom());
    let lw = match f.left {
        Side::None => 0.0,
        Side::Places if f.split => PLACES_SPLIT_W,
        Side::Places => PLACES_W,
        Side::Tree => TREE_W,
    };
    let left = (lw > 0.0).then(|| R::new(0.0, body.y, lw.min(w), body.h));
    let info_on = f.info && !f.split && f.left != Side::Tree;
    let iw = if info_on { INFO_W.min((w - lw).max(0.0)) } else { 0.0 };
    let info = info_on.then(|| R::new(w - iw, body.y, iw, body.h));
    let (x0, x1) = (lw, w - iw);
    let panes = if f.split {
        let pw = ((x1 - x0 - 1.0) / 2.0).max(0.0);
        vec![R::new(x0, body.y, pw, body.h), R::new(x0 + pw + 1.0, body.y, (x1 - x0 - 1.0 - pw).max(0.0), body.h)]
    } else {
        vec![R::new(x0, body.y, (x1 - x0).max(0.0), body.h)]
    };
    Areas { bar, left, panes, info, status, foot, body }
}

/// The address field: its crumbs (index in the look's, rect), the hint, or the field being typed in.
#[derive(Clone, Debug, PartialEq)]
pub struct Address {
    pub r: R,
    pub crumbs: Vec<(usize, R)>,
    pub cut: bool,
    pub hint: R,
    /// The label ("PFAD", "SUCHEN"), the text and the hint while typing.
    pub edit: Option<(R, R, R)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaceBox {
    pub head: Option<R>,
    pub r: R,
    pub eject: Option<R>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TreeBox {
    pub label: R,
    /// Where the rows scroll.
    pub view: R,
    pub rows: Vec<R>,
    pub note: R,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InfoBox {
    pub r: R,
    pub label: R,
    pub preview: R,
    pub title: R,
    pub rows: Vec<(R, R)>,
    pub open_with: Option<R>,
    pub note: R,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BarBox {
    pub r: R,
    pub slider: Option<(R, R)>,
    pub free: R,
    pub hint: R,
}

pub struct Layout {
    pub areas: Areas,
    pub back: R,
    pub forward: R,
    pub address: Option<Address>,
    pub switch: Option<(R, [(Mode, R); 3])>,
    pub sep: Option<R>,
    pub split: R,
    pub search: R,
    pub hidden: Option<R>,
    pub menu: R,
    pub places: Vec<PlaceBox>,
    pub tree: Option<TreeBox>,
    pub panes: Vec<PaneBox>,
    /// Each pane's crumbs (index, rect) in its crumb bar, and the "aktiv" label of the active one.
    pub pane_crumbs: Vec<Vec<(usize, R)>>,
    pub active_label: Option<R>,
    pub info: Option<InfoBox>,
    pub bar: Option<BarBox>,
    pub floats: Floats,
    pub card: Option<Card>,
    pub complete: Option<(R, Vec<R>)>,
}

/// The view switch's order on the boards: Symbole, Kompakt, Details.
pub const MODES: [Mode; 3] = [Mode::Icons, Mode::Tiles, Mode::Details];

pub fn flags_of(look: &BitsLook) -> Flags {
    let left = match look.left {
        Left::None => Side::None,
        Left::Places(_) => Side::Places,
        Left::Tree(_) => Side::Tree,
    };
    Flags { split: look.split, left, info: look.info.is_some() }
}

pub fn layout(look: &BitsLook, m: &Metrics) -> Layout {
    let (w, h) = crate::files_layout::design_size(look.size, m);
    let a = areas(w, h, flags_of(look));
    let bh = a.bar.h;
    let ty = (bh - TOOL_H) / 2.0;
    let back = R::new(PAD, ty, ROUND_W, TOOL_H);
    let forward = R::new(back.right() + GAP, ty, ROUND_W, TOOL_H);
    // Right to left: Menü, Suchen, Versteckte (while shown), Teilen, the separator, the view switch.
    let tf = m.font(Family::Ui, 13.0, Weight::Medium);
    let text_tool = |s: &str| PAD + 18.0 + 8.0 + m.width(&tf, s) + PAD;
    let mut x = w - PAD;
    let mut take = |tw: f32, th: f32| {
        x -= tw;
        let r = R::new(x, (bh - th) / 2.0, tw, th);
        x -= GAP;
        r
    };
    let menu = take(ROUND_W, TOOL_H);
    let search = take(ROUND_W, TOOL_H);
    let hidden = look.hidden.then(|| take(text_tool(crate::files_bits_text::HIDDEN), TOOL_H));
    let split = take(
        text_tool(if look.split { crate::files_bits_text::UNSPLIT } else { crate::files_bits_text::SPLIT }),
        TOOL_H,
    );
    let sep = take(13.0, 24.0);
    let sep = R::new(sep.x + 6.0, sep.y, 1.0, 24.0);
    let group = take(SWITCH_W, FIELD_H);
    let switch =
        std::array::from_fn(|i| (MODES[i], R::new(group.x + 4.0 + i as f32 * 38.0, group.y + 4.0, 36.0, 32.0)));
    let address = (!look.split).then(|| {
        let ax = forward.right() + GAP + 8.0;
        address(look, m, R::new(ax, (bh - FIELD_H) / 2.0, group.x - GAP - 8.0 - ax, FIELD_H))
    });
    let shapes = |i: usize| Shape {
        mode: look.panes.get(i).map_or(look.mode, |p| p.items.mode),
        paned: look.split,
        step: look.step,
    };
    let panes: Vec<PaneBox> = a
        .panes
        .iter()
        .enumerate()
        .map(|(i, r)| pane(*r, shapes(i), look.panes.get(i).is_some_and(|p| p.rights)))
        .collect();
    let pane_crumbs = panes
        .iter()
        .zip(&look.panes)
        .map(|(pb, pl)| pb.crumb_bar.map(|cb| pane_crumbs(m, pl, cb)).unwrap_or_default())
        .collect();
    let active_label = panes.get(look.active).and_then(|pb| pb.crumb_bar).map(|cb| {
        let lw = m.width(&m.label(10.0), "AKTIV");
        R::new(cb.right() - 10.0 - lw, cb.y, lw, cb.h)
    });
    let places = match &look.left {
        Left::Places(rows) => a.left.map(|l| places(rows, l, look.split)).unwrap_or_default(),
        _ => Vec::new(),
    };
    let tree = match &look.left {
        Left::Tree(t) => a.left.map(|l| tree(t.rows.len(), t.scroll, l)),
        _ => None,
    };
    let info = a.info.map(|r| info(look, m, r));
    let bar = a.status.map(|s| bar_box(look, m, s));
    let bottom = h - a.body.bottom();
    let shared = crate::files_layout_float::Shared { menus: &look.menus, note: look.note.as_deref(), props: look.props.as_ref(), pick: look.pick.as_ref() };
    let floats = parts(shared, None, m, (w, h, bottom));
    let card = look.card.as_ref().map(|c| card(c, m, a.body));
    // Under the address, or in the split view under the active pane's crumb bar.
    let field = match &address {
        Some(ad) => ad.edit.map(|_| ad.r),
        None => panes.get(look.active).and_then(|p| p.crumb_bar).filter(|_| look.panes.get(look.active).is_some_and(|p| p.edit.is_some())),
    };
    let complete = match (&look.complete, field) {
        (Some((rows, _)), Some(f)) if !rows.is_empty() => Some(complete(f, rows.len())),
        _ => None,
    };
    Layout {
        back,
        forward,
        address,
        switch: Some((group, switch)),
        sep: Some(sep),
        split,
        search,
        hidden,
        menu,
        places,
        tree,
        panes,
        pane_crumbs,
        active_label,
        info,
        bar,
        floats,
        card,
        complete,
        areas: a,
    }
}

/// Crumbs 30 high (padding 0 10, a 16 px icon and 8 before the name), `›` between them with 2 on each side and
/// after the last (Main.dc.html); leading ones that do not fit are left out for an ellipsis.
fn crumb_row(
    m: &Metrics,
    crumbs: &[crate::files_bits_look::CrumbLook],
    x0: f32,
    right: f32,
    y: f32,
    trailing: bool,
) -> (Vec<(usize, R)>, bool) {
    let f = m.font(Family::Ui, 14.0, Weight::Regular);
    let bold = m.font(Family::Ui, 14.0, Weight::SemiBold);
    let sep = 2.0 + m.width(&f, "›") + 2.0;
    let widths: Vec<f32> = crumbs
        .iter()
        .enumerate()
        .map(|(i, c)| {
            20.0 + if c.icon.is_some() { 24.0 } else { 0.0 }
                + m.width(if i + 1 == crumbs.len() { &bold } else { &f }, &c.text)
        })
        .collect();
    let need = |from: usize| {
        widths[from..].iter().map(|w| w + sep).sum::<f32>() - if trailing { 0.0 } else { sep }
            + if from > 0 { m.width(&f, "…") + sep } else { 0.0 }
    };
    let mut from = 0;
    while from + 1 < widths.len() && need(from) > right - x0 {
        from += 1;
    }
    let mut x = x0 + if from > 0 { m.width(&f, "…") + sep } else { 0.0 };
    let mut out = Vec::new();
    for (i, cw) in widths.iter().enumerate().skip(from) {
        let cw = cw.min((right - x).max(0.0));
        out.push((i, R::new(x, y, cw, 30.0)));
        x += cw + sep;
    }
    (out, from > 0)
}

fn address(look: &BitsLook, m: &Metrics, r: R) -> Address {
    let p = look.panes.get(look.active);
    let lf = m.label(10.0);
    let typing = p.and_then(|p| {
        p.edit
            .as_ref()
            .map(|_| crate::files_bits_text::PATH)
            .or(p.search.as_ref().map(|_| crate::files_bits_text::SEARCH))
    });
    if let Some(word) = typing {
        let lw = m.width(&lf, &word.to_uppercase());
        let hint = if word == crate::files_bits_text::PATH {
            crate::files_bits_text::PATH_HINT
        } else {
            crate::files_bits_text::SEARCH_HINT
        };
        let hw = m.width(&lf, &hint.to_uppercase());
        let label = R::new(r.x + 14.0, r.y, lw, r.h);
        let hint = R::new(r.right() - 14.0 - hw, r.y, hw, r.h);
        let text = R::new(label.right() + 10.0, r.y, (hint.x - 10.0 - label.right() - 10.0).max(0.0), r.h);
        return Address { r, crumbs: Vec::new(), cut: false, hint, edit: Some((label, text, hint)) };
    }
    let hw = m.width(&lf, &crate::files_bits_text::BAR_HINT.to_uppercase());
    let hint = R::new(r.right() - 1.0 - 8.0 - hw, r.y, hw, r.h);
    let (crumbs, cut) =
        p.map(|p| crumb_row(m, &p.crumbs, r.x + 7.0, hint.x - 8.0, r.y + (r.h - 30.0) / 2.0, true)).unwrap_or_default();
    Address { r, crumbs, cut, hint, edit: None }
}

fn pane_crumbs(m: &Metrics, p: &crate::files_bits_look::PaneLook, cb: R) -> Vec<(usize, R)> {
    if p.edit.is_some() || p.search.is_some() {
        return Vec::new();
    }
    crumb_row(m, &p.crumbs, cb.x + 10.0, cb.right() - 10.0 - 50.0, cb.y + (cb.h - 30.0) / 2.0, false).0
}

/// The places panel (padding 14 10, rows 2 apart): a section's label 20 high first ("Orte", padding 0 10 6), 38
/// later ones (padding 18 10 6); places 32, devices 70 (padding 8, the name, the bar 4, the caption) with a
/// stick's eject 28x28 at the right. The split view's panel (Geteilt.dc.html) has only rows of 32: devices too,
/// without bar, caption and eject.
fn places(rows: &[crate::files_bits_look::PlaceRow], l: R, split: bool) -> Vec<PlaceBox> {
    let mut y = l.y + 14.0;
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let head = row.head.as_ref().map(|_| {
            let top = if i == 0 { 0.0 } else { 18.0 };
            let r = R::new(l.x + 20.0, y + top, l.w - 40.0, 14.0);
            y += top + 14.0 + 6.0 + 2.0;
            r
        });
        let full = row.device.as_ref().filter(|_| !split);
        let rh = if full.is_some() { DEVICE_H } else { PLACE_H };
        let r = R::new(l.x + 10.0, y, l.w - 20.0, rh);
        let eject = full.filter(|d| d.eject).map(|_| R::new(r.right() - 10.0 - 28.0, r.y + 8.0, 28.0, 28.0));
        out.push(PlaceBox { head, r, eject });
        y += rh + 2.0;
    }
    out
}

/// The tree (Baum.dc.html: padding 14 10, rows 28 one apart under "Ordner", the note at the bottom); each row
/// with its disclosure's 12 px at its depth's indent (4 + 16 a level).
fn tree(n: usize, scroll: f32, l: R) -> TreeBox {
    let label = R::new(l.x + 18.0, l.y + 14.0, l.w - 36.0, 14.0);
    let note = R::new(l.x + 18.0, l.bottom() - 14.0 - 20.0, l.w - 36.0, 20.0);
    let view =
        R::new(l.x + 10.0, label.bottom() + 8.0 + 1.0, l.w - 20.0, (note.y - 8.0 - label.bottom() - 9.0).max(0.0));
    let rows =
        (0..n).map(|i| R::new(view.x, view.y + i as f32 * TREE_STEP - scroll, view.w, TREE_ROW)).collect();
    TreeBox { label, view, rows, note }
}

/// The tree's disclosure in row `r` at `depth`.
pub fn twist(r: R, depth: usize) -> R {
    R::new(r.x + 4.0 + 16.0 * depth as f32, r.y, 12.0, r.h)
}

/// A tree row's mark ("nur lesen", "Persönlich", "C: im Windows-Raum") for text `text_w` wide: Baum.dc.html's
/// `.tag` is font 10 on the root's line height 20 with padding 1 6 and a 1 px border, so 24 high and the text + 14
/// wide, at the row's right padding 8, in its middle.
pub fn tree_tag(r: R, text_w: f32) -> R {
    let w = text_w + 14.0;
    R::new(r.right() - 8.0 - w, r.y + (r.h - 24.0) / 2.0, w, 24.0)
}

/// How far the tree scrolls at most.
pub fn tree_max_scroll(n: usize, t: &TreeBox) -> f32 {
    (n as f32 * TREE_STEP - 1.0 - t.view.h).max(0.0)
}

/// The information panel (300 wide, padding 18, parts 14 apart): the label, the preview 198 high, the name, the
/// rows (label column 96, 8 apart), "Öffnen mit …" and the note at its bottom.
fn info(look: &BitsLook, m: &Metrics, r: R) -> InfoBox {
    let x = r.x + 18.0;
    let iw = (r.w - 36.0).max(0.0);
    let label = R::new(x, r.y + 18.0, iw, 14.0);
    let preview = R::new(x, label.bottom() + 14.0, iw, 198.0);
    let title = R::new(x, preview.bottom() + 14.0, iw, 24.0);
    let n = look.info.as_ref().map_or(0, |i| i.rows.len());
    let rows: Vec<(R, R)> = (0..n)
        .map(|i| {
            let y = title.bottom() + 14.0 + i as f32 * 28.0;
            (R::new(x, y, 96.0, 20.0), R::new(x + 96.0, y, iw - 96.0, 20.0))
        })
        .collect();
    let after = rows.last().map_or(title.bottom(), |(_, v)| v.bottom());
    let open_with = look.info.as_ref().filter(|i| i.open_with).map(|_| R::new(x, after + 14.0 + 4.0, iw, TOOL_H));
    let note_lines = look.info.as_ref().map_or(0, |i| {
        crate::chrome_draw::wrap(&m.font(Family::Ui, 12.0, Weight::Regular), &i.note, (iw * m.geo.board as f32) as i32)
            .len()
    });
    let nh = 20.0 * note_lines as f32;
    let note = R::new(x, r.bottom() - 18.0 - nh, iw, nh);
    InfoBox { r, label, preview, title, rows, open_with, note }
}

/// The status line (padding 0 18): the count at the left; the free space and the slider (its label "GRÖSSE" and
/// the 120 px range) at the right, or the keys' hint.
fn bar_box(look: &BitsLook, m: &Metrics, s: R) -> BarBox {
    let f = m.font(Family::Ui, 12.0, Weight::Regular);
    let lf = m.label(10.0);
    let right = s.right() - 18.0;
    let b = look.bar.as_ref();
    let (slider, edge) = match b.and_then(|b| b.slider) {
        Some(_) => {
            let track = R::new(right - SLIDER_W, s.y, SLIDER_W, s.h);
            let lw = m.width(&lf, &crate::files_bits_text::SIZE.to_uppercase());
            let label = R::new(track.x - 8.0 - lw, s.y, lw, s.h);
            (Some((label, track)), label.x - 16.0)
        }
        None => (None, right),
    };
    let hint = if slider.is_none() {
        let hw = m.width(&lf, &crate::files_bits_text::KEYS_HINT.to_uppercase());
        R::new(right - hw, s.y, hw, s.h)
    } else {
        R::new(right, s.y, 0.0, s.h)
    };
    let fw = b.map_or(0.0, |b| m.width(&f, &b.free));
    let free = if slider.is_some() { R::new(edge - fw, s.y, fw, s.h) } else { R::new(hint.x, s.y, 0.0, s.h) };
    BarBox { r: s, slider, free, hint }
}

/// The slider's step at `x` on its track.
pub fn step_at(track: R, x: f32) -> usize {
    let n = crate::files_bits::SLIDER_MAX as f32;
    ((((x - track.x) / track.w.max(1.0)) * (n - 1.0)).round().clamp(0.0, n - 1.0) as usize) + 1
}

impl Layout {
    /// What lies at (x, y): what floats first (the menus, the properties, the note, the copy card, the
    /// completion), then the window's parts; the pane that is not active is one part.
    pub fn hit(&self, look: &BitsLook, x: f32, y: f32) -> Option<Hit> {
        if let Some(h) = self.floats.hit(x, y) {
            return Some(h);
        }
        if let Some(c) = &self.card
            && let Some(h) = c.hit(x, y)
        {
            return Some(h);
        }
        if let Some((r, rows)) = &self.complete
            && r.contains(x, y)
        {
            return Some(
                rows.iter().position(|q| q.contains(x, y)).map_or(Hit::Panel, |i| Hit::Bits(BitsHit::Complete(i))),
            );
        }
        if look.dim {
            return Some(Hit::Panel);
        }
        let b = |h: BitsHit| Some(Hit::Bits(h));
        if self.back.contains(x, y) {
            return Some(Hit::Back);
        }
        if self.forward.contains(x, y) {
            return Some(Hit::Forward);
        }
        if let Some(a) = &self.address
            && a.r.contains(x, y)
        {
            return Some(
                a.crumbs
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .map_or(Hit::Address, |(i, _)| Hit::Bits(BitsHit::Crumb(*i))),
            );
        }
        if let Some((_, sw)) = &self.switch
            && let Some((m, _)) = sw.iter().find(|(_, r)| r.contains(x, y))
        {
            return b(BitsHit::View(*m));
        }
        for (r, h) in [
            (Some(self.split), BitsHit::Split),
            (Some(self.search), BitsHit::Search),
            (self.hidden, BitsHit::Hidden),
            (Some(self.menu), BitsHit::Menu),
        ] {
            if r.is_some_and(|r| r.contains(x, y)) {
                return b(h);
            }
        }
        if self.areas.bar.contains(x, y) {
            return None;
        }
        if let Some(i) = self.places.iter().position(|p| p.r.contains(x, y)) {
            return if self.places[i].eject.is_some_and(|e| e.contains(x, y)) {
                b(BitsHit::Eject(i))
            } else {
                b(BitsHit::Place(i))
            };
        }
        if let (Some(t), Left::Tree(tl)) = (&self.tree, &look.left)
            && t.view.contains(x, y)
        {
            let i = t.rows.iter().position(|r| r.contains(x, y))?;
            let tw = twist(t.rows[i], tl.rows.get(i).map_or(0, |r| r.depth));
            return if tw.contains(x, y) { b(BitsHit::Twist(i)) } else { b(BitsHit::Tree(i)) };
        }
        if self.areas.left.is_some_and(|l| l.contains(x, y)) {
            return None;
        }
        for (i, p) in self.panes.iter().enumerate() {
            if !p.r.contains(x, y) {
                continue;
            }
            if i != look.active {
                return b(BitsHit::Other);
            }
            return Some(self.pane_hit(look, i, x, y));
        }
        if let Some(inf) = &self.info
            && inf.r.contains(x, y)
        {
            return Some(if inf.open_with.is_some_and(|o| o.contains(x, y)) {
                Hit::Bits(BitsHit::OpenWith)
            } else {
                Hit::Panel
            });
        }
        if let Some(bb) = &self.bar
            && let Some((_, track)) = bb.slider
            && R::new(track.x, track.y, track.w, track.h).contains(x, y)
        {
            return b(BitsHit::Slider(step_at(track, x)));
        }
        None
    }

    fn pane_hit(&self, look: &BitsLook, i: usize, x: f32, y: f32) -> Hit {
        let p = &self.panes[i];
        if let Some(cb) = p.crumb_bar
            && cb.contains(x, y)
        {
            return self.pane_crumbs[i]
                .iter()
                .find(|(_, r)| r.contains(x, y))
                .map_or(Hit::Address, |(c, _)| Hit::Bits(BitsHit::Crumb(*c)));
        }
        if p.status.is_some_and(|s| s.contains(x, y)) {
            return Hit::Panel;
        }
        if let Some((_, cols)) = &p.head
            && let Some((h, _)) = cols.iter().find(|(_, r)| r.contains(x, y))
        {
            return match h {
                crate::files_bits_layout_panes::Head::Col(c) => Hit::Column(*c),
                crate::files_bits_layout_panes::Head::Rights => Hit::Panel,
            };
        }
        if !p.grid.view.contains(x, y) || look.panes[i].lines.is_some() {
            return Hit::Empty;
        }
        let it = &look.panes[i].items;
        (it.first..it.first + it.items.len())
            .find(|n| p.grid.cell(*n, it.scroll).within(&p.grid.view).contains(x, y))
            .map_or(Hit::Empty, Hit::Item)
    }

    /// The active pane's items whose cells meet the frame `f`.
    pub fn framed(&self, look: &BitsLook, f: &R) -> Vec<usize> {
        let (Some(p), Some(pl)) = (self.panes.get(look.active), look.panes.get(look.active)) else { return Vec::new() };
        let it = &pl.items;
        (it.first..it.first + it.items.len())
            .filter(|n| p.grid.cell(*n, it.scroll).within(&p.grid.view).meets(f))
            .collect()
    }
}

#[cfg(test)]
#[path = "files_bits_layout_tests.rs"]
mod tests;

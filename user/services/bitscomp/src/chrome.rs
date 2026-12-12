//! The chrome of Main.dc.html (WY-5) as pure geometry in logical pixels: the top bar (mark, back/forward, the
//! address bar, the ring button that folds Claude's sidebar), the favourites bar, the workspace list on the left,
//! Claude's sidebar on the right, the status bar. What is left in the middle is the work area for the tiles (or
//! the start page). Drawing (`chrome_draw`), hit testing (`hit`) and `ctl hot` all read this one layout.
//! WY-5c: both side bars fold away completely (theme.layout.workspaces_bar, theme.layout.claude_sidebar); a folded
//! one can be revealed over the tiles (`reveal`), and the folded list leaves a small button in the top bar.

use crate::layout::Rect;
use crate::reveal::Edge;
use crate::text::{Family, Font, Weight};
use crate::theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Back,
    Forward,
    Address,
    Ring,
    Fav(usize),
    Ws(usize),
    WsNew,
    Home,
    /// WY-5c: the list's fold button (on a revealed list it pins it).
    WsFold,
    /// WY-5c: the top bar's workspaces button while the list is folded (it brings the list back).
    WsButton,
    /// A (12.11.): the close x of workspace entry (chip) i.
    WsClose(usize),
    /// WY-12: an entry of the window list's minimised windows (restores it).
    Min(usize),
    /// DESK-LEFT: "+N" of the minimised windows that have no entry (opens the list of all of them).
    MinMore,
    /// DESK-LEFT: the small x of minimised window i (its entry, chip or line in the open list): closes it.
    MinClose(usize),
    /// PK-L1b: the "Programme" button left of the address field (opens and closes the program library).
    Programs,
    /// Wave 70 (TB): the TV item between the address and Claude's ring (blocks or opens the list of free times).
    Tv,
    /// Wave 70 (TB): a line of the TV item's open list of free times.
    TvPick(usize),
}

/// A workspace entry with its second line ("2 Kacheln · 3 Tabs"), and the lowest one (name only).
pub const WS_FULL: i32 = 58;
pub const WS_LOW: i32 = 30;
/// WY-12: the minimised windows' heading and entries.
pub const MIN_HEAD: i32 = 26;
pub const MIN_ROW: i32 = 38;

/// A favourite as the bar lays it out: its label and whether a program's icon goes before it (`fav_show`).
#[derive(Clone, Debug, PartialEq)]
pub struct FavItem {
    pub label: String,
    pub icon: bool,
}

/// What the layout depends on besides the theme.
#[derive(Clone, Debug, PartialEq)]
pub struct Inputs {
    /// The output in logical pixels.
    pub size: (i32, i32),
    pub favourites: Vec<FavItem>,
    pub workspaces: usize,
    /// WY-12: minimised windows of the shown workspace (the list's lower part).
    pub minimized: usize,
    /// A folded bar shown over the tiles for a while (pointer against its edge).
    pub reveal: Option<Edge>,
    /// Wave 70 (TB): the TV item's label while it is shown (fritzd's state says set up).
    pub tv: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chrome {
    pub top: Rect,
    pub mark: Rect,
    pub back: Rect,
    pub forward: Rect,
    /// PK-L1b: the "Programme" button.
    pub programs: Rect,
    pub address: Rect,
    /// Wave 70 (TB): the TV item, right of the address.
    pub tv: Option<Rect>,
    pub ring: Rect,
    pub favs: Option<Rect>,
    pub fav_items: Vec<Rect>,
    /// The list's place; it is there only when `list_shown`.
    pub list: Rect,
    pub list_shown: bool,
    /// Docked: the list takes its width from the tiles; else it is folded (or revealed over the tiles).
    pub list_docked: bool,
    pub ws_fold: Rect,
    pub ws_button: Option<Rect>,
    pub ws_title: Rect,
    pub ws_items: Vec<Rect>,
    /// A (12.11.): one close x per workspace entry; empty with a single workspace.
    pub ws_close: Vec<Rect>,
    pub ws_new: Rect,
    /// WY-12: the "MINIMIERT" heading and one entry per minimised window that fits, above "Startseite".
    pub min_title: Rect,
    pub min_items: Vec<Rect>,
    /// DESK-LEFT: each entry's x (shown while the pointer is on the entry).
    pub min_close: Vec<Rect>,
    /// DESK-LEFT (the Bühne since C): "+N" when not every minimised window has an entry, and the list it opens
    /// (one line per minimised window, oldest first; drawn and hit only while open; a zero rect where no room).
    pub min_more: Option<Rect>,
    pub min_list: Vec<Rect>,
    pub min_list_close: Vec<Rect>,
    pub home: Rect,
    /// Claude's sidebar when shown (docked or revealed).
    pub side: Option<Rect>,
    pub side_docked: bool,
    pub status: Option<Rect>,
    /// Between all bars: tiles or the start page.
    pub work: Rect,
}

/// A program's icon in the favourites bar (logical px, square) and the space between it and the name; the item's
/// padding is 10 px on each side as for a text alone.
pub const FAV_ICON: i32 = 16;
pub const FAV_ICON_GAP: i32 = 6;
pub const FAV_PAD: i32 = 10;

/// The space between two favourites in the bar.
pub const FAV_GAP: i32 = 6;
/// A favourite's height in the bar (logical px), centred in it; the drop marker of a dragged tile is as high.
pub const FAV_ITEM_H: i32 = 26;

/// The favourites bar's text style.
pub fn fav_font(t: &Theme) -> Font {
    t.font(Family::Ui, 13.0, Weight::Regular)
}

/// Logical width of `s` in `f` (measured at the output scale, so it matches what is drawn).
pub fn logical_width(f: &Font, s: &str, scale: f64) -> i32 {
    (f.width(s) as f64 / scale).ceil() as i32
}

/// DESK-LEFT: the classic list's line of minimised windows behind "+N".
pub const MIN_LIST_W: i32 = 320;
pub const MIN_LIST_H: i32 = 40;

/// The small x at the right end of a list entry (workspaces, minimised windows), shown on hover.
pub fn close_x(r: Rect) -> Rect {
    Rect { x: r.x + r.w - 32, y: r.y + (r.h - 24) / 2, w: 24, h: 24 }
}

pub fn layout(t: &Theme, i: &Inputs) -> Chrome {
    let (w, h) = (i.size.0.max(1), i.size.1.max(1));
    let (list_docked, side_docked) = (t.layout.workspaces, t.layout.sidebar);
    let bar = top_bar(t, w, list_docked, i.tv.as_deref());
    let mut y = bar.top.h;
    let (favs, fav_items) = if t.layout.favourites {
        let (bar, items) = favourites(t, i, w, y, list_docked);
        y += t.fav_h;
        (Some(bar), items)
    } else {
        (None, Vec::new())
    };
    let status = t.layout.statusbar.then(|| Rect { x: 0, y: h - t.status_h, w, h: t.status_h });
    let bottom = status.map_or(h, |s| s.y);
    let list = Rect { x: 0, y, w: t.list_w.min(w / 3), h: (bottom - y).max(1) };
    let ws_fold = Rect { x: list.x + list.w - 12 - 28, y: list.y + 12, w: 28, h: 28 };
    let ws_title = Rect { x: list.x + 20, y: list.y + 16, w: ws_fold.x - 8 - list.x - 20, h: 20 };
    let item_w = list.w - 24;
    let home = Rect { x: list.x + 12, y: list.y + list.h - 16 - 40, w: item_w, h: 40 };
    let iy = ws_title.y + ws_title.h + 6;
    let min = minimised(i, h, list, home, iy);
    let ws = workspace_entries(i, list, home, iy, min.h);
    let side_rect = Rect { x: w - t.side_w.min(w / 3), y, w: t.side_w.min(w / 3), h: list.h };
    let side = (side_docked || i.reveal == Some(Edge::Right)).then_some(side_rect);
    let left = if list_docked { list.x + list.w } else { 0 };
    let right = if side_docked { side_rect.x } else { w };
    let work = Rect { x: left, y, w: (right - left).max(1), h: list.h };
    Chrome {
        top: bar.top,
        mark: bar.mark,
        back: bar.back,
        forward: bar.forward,
        programs: bar.programs,
        address: bar.address,
        tv: bar.tv,
        ring: bar.ring,
        favs,
        fav_items,
        list,
        list_shown: list_docked || i.reveal == Some(Edge::Left),
        list_docked,
        ws_fold,
        ws_button: bar.ws_button,
        ws_title,
        ws_items: ws.items,
        ws_close: ws.close,
        ws_new: ws.new,
        min_title: min.title,
        min_items: min.items,
        min_close: min.close,
        min_more: min.more,
        min_list: min.list,
        min_list_close: min.list_close,
        home,
        side,
        side_docked,
        status,
        work,
    }
}

/// The top bar's parts: the workspace button (while the list is folded), the mark, back and forward, the
/// programs button, the address and Claude's ring.
struct TopBar {
    top: Rect,
    ws_button: Option<Rect>,
    mark: Rect,
    back: Rect,
    forward: Rect,
    programs: Rect,
    address: Rect,
    tv: Option<Rect>,
    ring: Rect,
}

fn top_bar(t: &Theme, w: i32, list_docked: bool, tv: Option<&str>) -> TopBar {
    let top = Rect { x: 0, y: 0, w, h: t.top_h };
    let mid = |hh: i32| top.y + (top.h - hh) / 2;
    let ws_button = (!list_docked).then(|| Rect { x: 16, y: mid(36), w: 36, h: 36 });
    let mark = Rect { x: ws_button.map_or(16, |b| b.x + b.w + 12), y: mid(26), w: 184, h: 26 };
    let back = Rect { x: mark.x + mark.w + 12, y: mid(36), w: 36, h: 36 };
    let forward = Rect { x: back.x + back.w + 12, ..back };
    let ring = Rect { x: w - 16 - 40, y: mid(40), w: 40, h: 40 };
    let programs = Rect { x: forward.x + forward.w + 12, ..back };
    let ax = programs.x + programs.w + 12;
    let tv = tv.map(|l| {
        let tw = crate::tv_draw::item_w(t, l);
        Rect { x: ring.x - 12 - tw, y: mid(36), w: tw, h: 36 }
    });
    let end = tv.map_or(ring.x, |r| r.x);
    let address = Rect { x: ax, y: mid(40), w: (end - 12 - ax).max(40), h: 40 };
    TopBar { top, ws_button, mark, back, forward, programs, address, tv, ring }
}

/// The favourites bar at `y` and the favourites that fit in it, from the left.
fn favourites(t: &Theme, i: &Inputs, w: i32, y: i32, list_docked: bool) -> (Rect, Vec<Rect>) {
    let bar = Rect { x: 0, y, w, h: t.fav_h };
    let f = fav_font(t);
    let mut x = if list_docked { t.list_w + 16 } else { 16 };
    let mut items = Vec::new();
    for a in &i.favourites {
        let iw = logical_width(&f, &a.label, t.scale) + 2 * FAV_PAD + if a.icon { FAV_ICON + FAV_ICON_GAP } else { 0 };
        if x + iw > w - 16 {
            break;
        }
        items.push(Rect { x, y: y + (t.fav_h - FAV_ITEM_H) / 2, w: iw, h: FAV_ITEM_H });
        x += iw + FAV_GAP;
    }
    (bar, items)
}

/// The list's minimised windows above "Startseite": their title, rows with their x, "+N" and its list; `h` is
/// what they take of the list.
struct Minimised {
    title: Rect,
    items: Vec<Rect>,
    close: Vec<Rect>,
    more: Option<Rect>,
    list: Vec<Rect>,
    list_close: Vec<Rect>,
    h: i32,
}

/// `iy`: where the workspace entries begin.
fn minimised(i: &Inputs, h: i32, list: Rect, home: Rect, iy: i32) -> Minimised {
    let item_w = list.w - 24;
    // WY-12: the minimised windows above "Startseite", as many as leave room for one low workspace entry and
    // the "+" button; DESK-LEFT: when not all fit, the last place is "+N", which opens the list of all of them.
    let fit = ((home.y - 6 - (iy + WS_LOW + 6 + 52) - MIN_HEAD) / MIN_ROW).max(0) as usize;
    let over = i.minimized > fit && fit > 0;
    let shown_min = if over { fit - 1 } else { i.minimized.min(fit) };
    let rows = shown_min + over as usize;
    let min_h = if rows > 0 { MIN_HEAD + rows as i32 * MIN_ROW } else { 0 };
    let min_title = Rect { x: list.x + 20, y: home.y - 6 - min_h, w: item_w - 8, h: 20 };
    let row_at = |k: usize| Rect { x: list.x + 12, y: min_title.y + MIN_HEAD + k as i32 * MIN_ROW, w: item_w, h: MIN_ROW - 4 };
    let min_items: Vec<Rect> = (0..shown_min).map(row_at).collect();
    let min_close = min_items.iter().map(|r| close_x(*r)).collect();
    let min_more = over.then(|| row_at(shown_min));
    // The list right of the window list, upwards from the "+N" line's foot; lines that would reach above the
    // list's top are left out (Alt+Tab reaches them).
    let min_list: Vec<Rect> = match min_more {
        Some(m) => (0..i.minimized)
            .map(|k| {
                let y = m.y + m.h - (i.minimized - k) as i32 * (MIN_LIST_H + 4) + 4;
                if y < list.y + 8 { Rect { x: 0, y: h + 1, w: 0, h: 0 } } else { Rect { x: list.x + list.w + 8, y, w: MIN_LIST_W, h: MIN_LIST_H } }
            })
            .collect(),
        None => Vec::new(),
    };
    let min_list_close = min_list.iter().map(|r| if r.w > 0 { close_x(*r) } else { *r }).collect();
    Minimised { title: min_title, items: min_items, close: min_close, more: min_more, list: min_list, list_close: min_list_close, h: min_h }
}

/// The workspace entries from `iy` down, their x and the "+" under them.
struct Entries {
    items: Vec<Rect>,
    close: Vec<Rect>,
    new: Rect,
}

fn workspace_entries(i: &Inputs, list: Rect, home: Rect, mut iy: i32, min_h: i32) -> Entries {
    let item_w = list.w - 24;
    // Many workspaces: the entries get lower (name only below `WS_FULL`) until they fit; what still does not fit
    // is reached by Ctrl+Alt+digit and `ctl ws` (`ws_shown`).
    let room = home.y - 6 - 52 - iy - min_h;
    let n = i.workspaces.max(1) as i32;
    let item_h = (room / n - 6).clamp(WS_LOW, WS_FULL);
    let mut ws_items = Vec::new();
    for _ in 0..i.workspaces {
        ws_items.push(Rect { x: list.x + 12, y: iy, w: item_w, h: item_h });
        iy += item_h + 6;
    }
    let ws_new = Rect { x: list.x + 12, y: iy + 6, w: item_w, h: 40 };
    let ws_close = if ws_items.len() < 2 { Vec::new() } else { ws_items.iter().map(|r| close_x(Rect { h: r.h.min(40), ..*r })).collect() };
    Entries { items: ws_items, close: ws_close, new: ws_new }
}

impl Chrome {
    /// The chrome part under (x, y); `None` over the work area or empty chrome.
    pub fn hit(&self, x: f64, y: f64) -> Option<Part> {
        let parts = [
            (self.back, Part::Back),
            (self.forward, Part::Forward),
            (self.programs, Part::Programs),
            (self.address, Part::Address),
            (self.ring, Part::Ring),
        ];
        if let Some((_, p)) = parts.iter().find(|(r, _)| r.contains(x, y)) {
            return Some(*p);
        }
        if self.ws_button.is_some_and(|b| b.contains(x, y)) {
            return Some(Part::WsButton);
        }
        if self.tv.is_some_and(|b| b.contains(x, y)) {
            return Some(Part::Tv);
        }
        if let Some(i) = self.fav_items.iter().position(|r| r.contains(x, y)) {
            return Some(Part::Fav(i));
        }
        if !self.list_shown {
            return None;
        }
        if self.ws_fold.contains(x, y) {
            return Some(Part::WsFold);
        }
        if let Some(i) = self.ws_close.iter().take(self.ws_shown()).position(|r| r.contains(x, y)) {
            return Some(Part::WsClose(i));
        }
        if let Some(i) = self.ws_items[..self.ws_shown()].iter().position(|r| r.contains(x, y)) {
            return Some(Part::Ws(i));
        }
        // The "+" button can be pushed below the list's end by many workspaces: then it is not there.
        if self.ws_new.contains(x, y) && self.ws_new.y + self.ws_new.h <= self.list_end() {
            return Some(Part::WsNew);
        }
        // The x lies on its entry, so it is asked first.
        if let Some(i) = self.min_close.iter().take(self.min_items.len()).position(|r| r.contains(x, y)) {
            return Some(Part::MinClose(i));
        }
        if let Some(i) = self.min_items.iter().position(|r| r.contains(x, y)) {
            return Some(Part::Min(i));
        }
        if self.min_more.is_some_and(|r| r.contains(x, y)) {
            return Some(Part::MinMore);
        }
        if self.home.contains(x, y) {
            return Some(Part::Home);
        }
        None
    }

    /// Whether (x, y) is on any bar (and so not on the work area); a revealed bar lies over the work area.
    pub fn covers(&self, x: f64, y: f64) -> bool {
        !self.work.contains(x, y) || self.overlay().is_some_and(|r| r.contains(x, y))
    }

    /// The bar revealed over the tiles, if any.
    pub fn overlay(&self) -> Option<Rect> {
        if self.list_shown && !self.list_docked {
            return Some(self.list);
        }
        self.side.filter(|_| !self.side_docked)
    }

    /// The folded bar whose screen edge (x, y) is against: the outermost logical pixel column beside the bar's
    /// place.
    pub fn edge_at(&self, x: f64, y: f64) -> Option<Edge> {
        let rows = |r: Rect| y >= r.y as f64 && y < (r.y + r.h) as f64;
        if !self.list_docked && x < 1.0 && rows(self.list) {
            return Some(Edge::Left);
        }
        if !self.side_docked && x >= (self.top.w - 1) as f64 && rows(self.list) {
            return Some(Edge::Right);
        }
        None
    }

    /// Workspace entries that fit above the "Startseite" link.
    pub fn ws_shown(&self) -> usize {
        self.ws_items.iter().take_while(|r| r.y + r.h <= self.list_end() - 6).count()
    }

    /// Where the workspace part of the list ends: at the minimised windows (WY-12), else at "Startseite".
    pub fn list_end(&self) -> i32 {
        if self.min_items.is_empty() && self.min_more.is_none() { self.home.y } else { self.min_title.y }
    }
}

#[cfg(test)]
#[path = "chrome_tests.rs"]
mod tests;

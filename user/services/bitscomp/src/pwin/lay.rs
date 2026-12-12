//! A program window's parts laid out in its content rectangle (logical px), with the design's tokens: what is drawn
//! (`Item`s, each with the rectangle it may draw in), what reacts to the mouse (`hits`) and what scrolls (`areas`).
//! Nothing comes from the program but the tree: no size, no position. Every clip is the window's content or a part
//! of it, so nothing is laid out outside the window. A list or scroll area lays out only what is on screen: its
//! rows have one height, so the first and last shown follow from the offset without touching the others.

use std::collections::HashMap;

use progwin::{Icon, Node, Role};

use crate::layout::Rect;
use crate::text::Font;
use crate::theme::{Style, Theme};

/// The sizes of the parts, board px of the design (tokens.json) made logical (`Theme::board / Theme::scale`).
pub struct M {
    pub k: f64,
    pub scale: f64,
    pub gap: i32,
    pub pad: i32,
    pub small: i32,
    pub ctl_h: i32,
    pub field_h: i32,
    pub row_h: i32,
    pub row2_h: i32,
    pub side_w: i32,
    pub tab_h: i32,
    pub badge_h: i32,
    pub min_fill: i32,
    pub bar_h: i32,
    pub image_h: i32,
    pub l_titel: i32,
    pub l_zahl: i32,
    pub l_text: i32,
    pub l_klein: i32,
    pub titel: Font,
    pub zahl: Font,
    pub text: Font,
    pub klein: Font,
}

impl M {
    pub fn of(t: &Theme) -> M {
        let k = t.board / t.scale;
        let b = |px: f64| (px * k).round() as i32;
        let line = |s: Style| b(crate::theme::line_height(s) as f64);
        M {
            k,
            scale: t.scale,
            gap: b(t.space[3] as f64),
            pad: b(t.space[4] as f64),
            small: b(t.space[1] as f64),
            ctl_h: b(40.0),
            field_h: b(44.0),
            row_h: b(48.0),
            row2_h: b(64.0),
            side_w: b(240.0),
            tab_h: b(44.0),
            badge_h: b(26.0),
            min_fill: b(160.0),
            bar_h: b(8.0),
            image_h: b(120.0),
            l_titel: line(Style::Titel),
            l_zahl: line(Style::Zahl),
            l_text: line(Style::Text),
            l_klein: line(Style::Klein),
            titel: t.style(Style::Titel),
            zahl: t.style(Style::Zahl),
            text: t.style(Style::Text),
            klein: t.style(Style::Klein),
        }
    }

    /// A text's width in logical px.
    pub fn w(&self, f: &Font, s: &str) -> i32 {
        (f.width(s) as f64 / self.scale).ceil() as i32
    }
}

/// How a picture is shown now.
#[derive(Clone, Debug, PartialEq)]
pub enum Pic {
    /// Decoded: its size in physical px.
    Ready(u32, u32),
    Waiting,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Card(Role),
    Heading(String),
    Text(Vec<String>, Role),
    Number { value: String, unit: String, label: String, role: Role },
    Badge(String, Role),
    Button { text: String, role: Role, enabled: bool },
    IconButton(Icon, Role),
    Toggle { label: String, on: bool },
    Field { label: String, text: String, hint: String },
    Row { text: String, detail: String, badge: String, selected: bool, index: u32 },
    Tab { text: String, chosen: bool },
    Side { text: String, chosen: bool },
    Image { alt: String, pic: Pic },
    Progress { permille: u16, label: String },
    Empty { title: String, lines: Vec<String> },
}

/// One thing drawn: the part it belongs to, its rectangle and the rectangle it may draw in (`clip`, inside the
/// content and every scroll area around it).
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub rect: Rect,
    pub clip: Rect,
    pub paint: Paint,
}

/// What a click does where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hit {
    Press(String),
    Row(String, u32),
    Tab(String, u32),
    Toggle(String, bool),
    Field(String),
}

/// A scroll area: its id ("" is the window's own), where it shows and how far it scrolls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Area {
    pub id: String,
    pub view: Rect,
    pub max: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Laid {
    pub content: Rect,
    pub items: Vec<Item>,
    pub hits: Vec<(Hit, Rect)>,
    pub areas: Vec<Area>,
    /// List rows laid out (only those on screen).
    pub rows_laid: usize,
}

/// The inputs a layout reads besides the tree.
pub struct Ins<'a> {
    pub scroll: &'a HashMap<String, i32>,
    pub pics: &'a HashMap<String, Pic>,
    /// Wrapped text by part id and width, kept while the look stays (a scroll lays out again, wraps nothing).
    pub wraps: &'a mut HashMap<String, (i32, Vec<String>)>,
}

struct Lay<'a, 'b> {
    m: &'a M,
    ins: &'a mut Ins<'b>,
    out: Laid,
}

fn shown(n: &Node) -> bool {
    !matches!(n, Node::Confirm { .. })
}

fn fills(n: &Node) -> bool {
    matches!(n, Node::Scroll { .. } | Node::List { .. })
}

/// Lays out `root` in `content`. A window whose parts do not fit (its scroll areas and lists at their least) scrolls
/// as a whole, under the area id "".
pub fn lay(root: &Node, content: Rect, m: &M, ins: &mut Ins) -> Laid {
    let mut l = Lay { m, ins, out: Laid { content, ..Default::default() } };
    if content.w <= 0 || content.h <= 0 {
        return l.out;
    }
    if l.height(root, content.w, true) <= content.h {
        l.place(root, content, content, true);
    } else {
        let total = l.height(root, content.w, false);
        let max = (total - content.h).max(0);
        let off = l.ins.scroll.get("").copied().unwrap_or(0).clamp(0, max);
        l.out.areas.push(Area { id: String::new(), view: content, max });
        l.place(root, Rect { y: content.y - off, h: total, ..content }, content, false);
    }
    l.out
}

impl Lay<'_, '_> {
    fn wrapped(&mut self, id: &str, f: &Font, text: &str, w: i32) -> Vec<String> {
        if let Some((_, lines)) = self.ins.wraps.get(id).filter(|(ww, _)| *ww == w) {
            return lines.clone();
        }
        let lines = crate::text::lines(f, text, (w as f64 * self.m.scale) as i32);
        self.ins.wraps.insert(id.to_string(), (w, lines.clone()));
        lines
    }

    fn row_h(&self, rows: &[progwin::ListRow]) -> i32 {
        if rows.iter().any(|r| !r.detail.is_empty()) { self.m.row2_h } else { self.m.row_h }
    }

    /// The width a part takes in a row (None: it shares what is left).
    fn natural_w(&self, n: &Node) -> Option<i32> {
        let m = self.m;
        match n {
            Node::Button { text, .. } => Some(m.w(&m.text, text) + 2 * m.pad),
            Node::IconButton { .. } => Some(m.ctl_h),
            Node::Badge { text, .. } => Some(m.w(&m.klein, text) + 2 * m.small + m.small),
            Node::Toggle { label, .. } => Some(m.w(&m.text, label) + m.small + m.field_h),
            Node::Number { value, unit, label, .. } => Some((m.w(&m.zahl, value) + m.small + m.w(&m.klein, unit)).max(m.w(&m.klein, label))),
            _ => None,
        }
    }

    fn row_widths(&self, children: &[Node], w: i32) -> Vec<i32> {
        let kids: Vec<&Node> = children.iter().filter(|c| shown(c)).collect();
        let nat: Vec<Option<i32>> = kids.iter().map(|c| self.natural_w(c)).collect();
        let gaps = self.m.gap * (kids.len().max(1) as i32 - 1);
        let fixed: i32 = nat.iter().flatten().sum();
        let flex = nat.iter().filter(|n| n.is_none()).count() as i32;
        let share = if flex > 0 { ((w - fixed - gaps) / flex).max(0) } else { 0 };
        nat.iter().map(|n| n.unwrap_or(share)).collect()
    }

    fn stack_h(&mut self, children: &[Node], w: i32, bounded: bool) -> i32 {
        let mut h = 0;
        let mut n = 0;
        for c in children.iter().filter(|c| shown(c)) {
            h += self.height(c, w, bounded && fills(c));
            n += 1;
        }
        h + self.m.gap * (n.max(1) - 1)
    }

    /// A part's height at width `w`; `bounded`: a scroll area or list there takes its least, as it would in a
    /// column of fixed height.
    fn height(&mut self, n: &Node, w: i32, bounded: bool) -> i32 {
        let m = self.m;
        match n {
            Node::Column { children, .. } => self.stack_h(children, w, bounded),
            Node::Scroll { children, .. } => if bounded { m.min_fill } else { self.stack_h(children, w, false) },
            Node::Card { children, .. } => 2 * m.pad + self.stack_h(children, w - 2 * m.pad, false),
            Node::Row { children, .. } => {
                let ws = self.row_widths(children, w);
                let kids: Vec<&Node> = children.iter().filter(|c| shown(c)).collect();
                kids.iter().zip(ws).map(|(c, cw)| self.height(c, cw, false)).max().unwrap_or(0)
            }
            Node::Side { items, children, .. } => {
                let sw = m.side_w.min(w / 3);
                (items.len() as i32 * m.tab_h).max(self.stack_h(children, w - sw - m.gap, bounded))
            }
            Node::Heading { .. } => m.l_titel,
            Node::Text { id, text, .. } => {
                let f = &m.text;
                self.wrapped(id, f, text, w).len() as i32 * m.l_text
            }
            Node::Number { label, .. } => m.l_zahl + if label.is_empty() { 0 } else { m.l_klein },
            Node::Badge { .. } => m.badge_h,
            Node::Button { .. } | Node::IconButton { .. } | Node::Toggle { .. } => m.ctl_h,
            Node::Field { .. } => m.l_klein + m.small / 2 + m.field_h,
            Node::List { rows, .. } => if bounded { m.min_fill } else { rows.len() as i32 * self.row_h(rows) },
            Node::Tabs { .. } => m.tab_h,
            Node::Image { id, .. } => self.image_size(id, w).1,
            Node::Progress { label, .. } => m.bar_h + if label.is_empty() { 0 } else { m.small / 2 + m.l_klein },
            Node::Empty { id, text, .. } => {
                let f = &m.text;
                2 * m.pad + m.l_titel + self.wrapped(id, f, text, w - 2 * m.pad).len() as i32 * m.l_text
            }
            Node::Confirm { .. } => 0,
        }
    }

    /// A picture's size at most `w` wide: its own size (logical), smaller to fit, never larger.
    fn image_size(&self, id: &str, w: i32) -> (i32, i32) {
        match self.ins.pics.get(id) {
            Some(Pic::Ready(pw, ph)) if *pw > 0 && *ph > 0 => {
                let (lw, lh) = (*pw as f64 / self.m.scale, *ph as f64 / self.m.scale);
                let f = (w.max(1) as f64 / lw).min(1.0);
                ((lw * f).round().max(1.0) as i32, (lh * f).round().max(1.0) as i32)
            }
            _ => (w, self.m.image_h),
        }
    }

    fn item(&mut self, id: &str, rect: Rect, clip: Rect, paint: Paint) {
        if rect.clip(clip).is_some() {
            self.out.items.push(Item { id: id.to_string(), rect, clip, paint });
        }
    }

    fn hit(&mut self, hit: Hit, rect: Rect, clip: Rect) {
        if let Some(r) = rect.clip(clip) {
            self.out.hits.push((hit, r));
        }
    }

    fn stack(&mut self, children: &[Node], r: Rect, clip: Rect, bounded: bool) {
        let kids: Vec<&Node> = children.iter().filter(|c| shown(c)).collect();
        let mut hs: Vec<i32> = kids.iter().map(|c| if bounded && fills(c) { -1 } else { self.height(c, r.w, false) }).collect();
        let nfill = hs.iter().filter(|h| **h < 0).count() as i32;
        if nfill > 0 {
            let used: i32 = hs.iter().filter(|h| **h >= 0).sum::<i32>() + self.m.gap * (kids.len() as i32 - 1);
            let each = ((r.h - used) / nfill).max(self.m.min_fill);
            hs.iter_mut().filter(|h| **h < 0).for_each(|h| *h = each);
        }
        let mut y = r.y;
        for (c, h) in kids.into_iter().zip(hs) {
            if y >= clip.y + clip.h {
                break;
            }
            let rect = Rect { x: r.x, y, w: r.w, h };
            if y + h > clip.y {
                self.place(c, rect, clip, bounded && fills(c));
            }
            y += h + self.m.gap;
        }
    }

    fn place(&mut self, n: &Node, r: Rect, clip: Rect, bounded: bool) {
        let Some(clip) = r.clip(clip) else { return };
        let m = self.m;
        let id = n.id();
        // A part in a row or a column that is narrower than itself is cut at its own edge.
        let left = |w: i32| Rect { w: w.min(r.w), ..r };
        match n {
            Node::Column { children, .. } => self.stack(children, r, clip, bounded),
            Node::Scroll { children, .. } if bounded => {
                let total = self.stack_h(children, r.w, false);
                let max = (total - r.h).max(0);
                let off = self.ins.scroll.get(id).copied().unwrap_or(0).clamp(0, max);
                self.out.areas.push(Area { id: id.to_string(), view: clip, max });
                self.stack(children, Rect { y: r.y - off, h: total, ..r }, clip, false);
            }
            Node::Scroll { children, .. } => self.stack(children, r, clip, false),
            Node::Card { role, children, .. } => {
                self.item(id, r, clip, Paint::Card(*role));
                let inner = Rect { x: r.x + m.pad, y: r.y + m.pad, w: r.w - 2 * m.pad, h: r.h - 2 * m.pad };
                if let Some(c) = inner.clip(clip) {
                    self.stack(children, inner, c, false);
                }
            }
            Node::Row { children, .. } => {
                let ws = self.row_widths(children, r.w);
                let mut x = r.x;
                for (c, w) in children.iter().filter(|c| shown(c)).zip(ws) {
                    let h = self.height(c, w, false);
                    self.place(c, Rect { x, y: r.y, w, h }, clip, false);
                    x += w + m.gap;
                }
            }
            Node::Side { items, chosen, children, .. } => {
                let sw = m.side_w.min(r.w / 3);
                for (i, text) in items.iter().enumerate() {
                    let b = Rect { x: r.x, y: r.y + i as i32 * m.tab_h, w: sw, h: m.tab_h };
                    self.item(id, b, clip, Paint::Side { text: text.clone(), chosen: i as u32 == *chosen });
                    self.hit(Hit::Tab(id.to_string(), i as u32), b, clip);
                }
                let page = Rect { x: r.x + sw + m.gap, w: r.w - sw - m.gap, ..r };
                if let Some(c) = page.clip(clip) {
                    self.stack(children, page, c, bounded);
                }
            }
            Node::Heading { text, .. } => self.item(id, r, clip, Paint::Heading(text.clone())),
            Node::Text { text, role, .. } => {
                let f = &m.text;
                let lines = self.wrapped(id, f, text, r.w);
                self.item(id, r, clip, Paint::Text(lines, *role));
            }
            Node::Number { value, unit, label, role, .. } => {
                let p = Paint::Number { value: value.clone(), unit: unit.clone(), label: label.clone(), role: *role };
                self.item(id, r, clip, p);
            }
            Node::Badge { text, role, .. } => {
                let w = self.natural_w(n).unwrap_or(r.w);
                self.item(id, Rect { h: m.badge_h, ..left(w) }, clip, Paint::Badge(text.clone(), *role));
            }
            Node::Button { text, role, enabled, .. } => {
                let b = Rect { h: m.ctl_h, ..left(self.natural_w(n).unwrap_or(r.w)) };
                self.item(id, b, clip, Paint::Button { text: text.clone(), role: *role, enabled: *enabled });
                if *enabled {
                    self.hit(Hit::Press(id.to_string()), b, clip);
                }
            }
            Node::IconButton { icon, role, .. } => {
                let b = Rect { h: m.ctl_h, ..left(m.ctl_h) };
                self.item(id, b, clip, Paint::IconButton(*icon, *role));
                self.hit(Hit::Press(id.to_string()), b, clip);
            }
            Node::Toggle { label, on, .. } => {
                let b = Rect { h: m.ctl_h, ..left(self.natural_w(n).unwrap_or(r.w)) };
                self.item(id, b, clip, Paint::Toggle { label: label.clone(), on: *on });
                self.hit(Hit::Toggle(id.to_string(), !*on), b, clip);
            }
            Node::Field { label, text, hint, .. } => {
                self.item(id, r, clip, Paint::Field { label: label.clone(), text: text.clone(), hint: hint.clone() });
                let b = Rect { y: r.y + m.l_klein + m.small / 2, h: m.field_h, ..r };
                self.hit(Hit::Field(id.to_string()), b, clip);
            }
            Node::List { rows, selected, .. } => {
                let rh = self.row_h(rows);
                let total = rows.len() as i32 * rh;
                let top = if bounded {
                    let max = (total - r.h).max(0);
                    let off = self.ins.scroll.get(id).copied().unwrap_or(0).clamp(0, max);
                    self.out.areas.push(Area { id: id.to_string(), view: clip, max });
                    r.y - off
                } else {
                    r.y
                };
                let first = ((clip.y - top) / rh).max(0) as usize;
                let last = (((clip.y + clip.h - top) + rh - 1) / rh).max(0) as usize;
                for i in first..last.min(rows.len()) {
                    let row = &rows[i];
                    let b = Rect { x: r.x, y: top + i as i32 * rh, w: r.w, h: rh };
                    let p = Paint::Row { text: row.text.clone(), detail: row.detail.clone(), badge: row.badge.clone(), selected: *selected == Some(i as u32), index: i as u32 };
                    self.item(id, b, clip, p);
                    self.hit(Hit::Row(id.to_string(), i as u32), b, clip);
                    self.out.rows_laid += 1;
                }
            }
            Node::Tabs { tabs, chosen, .. } => {
                let mut x = r.x;
                for (i, text) in tabs.iter().enumerate() {
                    let w = m.w(&m.text, text) + 2 * m.pad;
                    let b = Rect { x, y: r.y, w, h: m.tab_h };
                    self.item(id, b, clip, Paint::Tab { text: text.clone(), chosen: i as u32 == *chosen });
                    self.hit(Hit::Tab(id.to_string(), i as u32), b, clip);
                    x += w + m.small;
                }
            }
            Node::Image { alt, .. } => {
                let (w, h) = self.image_size(id, r.w);
                let pic = self.ins.pics.get(id).cloned().unwrap_or(Pic::Waiting);
                self.item(id, Rect { w, h, ..r }, clip, Paint::Image { alt: alt.clone(), pic });
            }
            Node::Progress { permille, label, .. } => self.item(id, r, clip, Paint::Progress { permille: *permille, label: label.clone() }),
            Node::Empty { title, text, .. } => {
                let f = &m.text;
                let lines = self.wrapped(id, f, text, r.w - 2 * m.pad);
                self.item(id, r, clip, Paint::Empty { title: title.clone(), lines });
            }
            Node::Confirm { .. } => {}
        }
    }
}

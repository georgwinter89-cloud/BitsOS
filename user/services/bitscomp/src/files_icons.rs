//! Wave 60: the file view's icons, the draft's own inline SVGs (24-unit view box, round caps) redrawn as vector
//! strokes in `Canvas` (plan/spec/desktop-v2/INVENTORY.md §2: no image files). Curves of the SVG paths are drawn
//! as their corner points; the arc of "Aktualisieren" is a dashed ring's one dash.

use crate::canvas::{Box2, Canvas};
use crate::files_look::{ChoiceIcon, Ico, MenuIcon, Tool};
use crate::theme::{Rgba, Theme};

/// What can be drawn: the look's icons and the controls' own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Ico(Ico),
    Plus,
    Cut,
    Copy,
    Paste,
    Rename,
    Sort,
    Grid,
    List,
    Info,
    Back,
    Forward,
    Up,
    Refresh,
    Search,
    Chevron,
    Open,
    Path,
    Check,
    Compare,
    /// Wave 61, the BitsOS look's own (plan/spec/dateiansicht-bitsos/project): a stick's eject, "Teilen", the
    /// views Kompakt, the menu button, "Versteckte" and the root `/` of the places.
    Eject,
    Split,
    Compact,
    Lines,
    Eye,
    Root,
}

/// The shape of a command bar button (`list`: the view menu's button in the details view, Ordner.dc.html).
pub fn of_tool(t: Tool, list: bool) -> Shape {
    match t {
        Tool::New => Shape::Plus,
        Tool::Cut => Shape::Cut,
        Tool::Copy => Shape::Copy,
        Tool::Paste => Shape::Paste,
        Tool::Rename => Shape::Rename,
        Tool::Delete => Shape::Ico(Ico::Trash),
        Tool::Sort => Shape::Sort,
        Tool::View if list => Shape::List,
        Tool::View => Shape::Grid,
        Tool::Details => Shape::Info,
    }
}

pub fn of_menu(i: MenuIcon) -> Shape {
    match i {
        MenuIcon::Open => Shape::Open,
        MenuIcon::OpenWith | MenuIcon::View => Shape::Grid,
        MenuIcon::Cut => Shape::Cut,
        MenuIcon::Copy => Shape::Copy,
        MenuIcon::Path => Shape::Path,
        MenuIcon::Rename => Shape::Rename,
        MenuIcon::Trash => Shape::Ico(Ico::Trash),
        MenuIcon::Info => Shape::Info,
        MenuIcon::Folder => Shape::Ico(Ico::Folder),
        MenuIcon::Paste => Shape::Paste,
        MenuIcon::Sort => Shape::Sort,
        MenuIcon::Refresh => Shape::Refresh,
    }
}

pub fn of_choice(c: ChoiceIcon) -> Shape {
    match c {
        ChoiceIcon::Replace => Shape::Check,
        ChoiceIcon::Skip => Shape::Forward,
        ChoiceIcon::Compare => Shape::Compare,
    }
}

/// An icon's own colour as the draft gives it (Main.dc.html's navigation pane and tiles, Ordner.dc.html's rows).
pub fn colour(t: &Theme, i: Ico) -> Rgba {
    match i {
        Ico::Desktop | Ico::Video | Ico::Image => t.kontext[2],
        Ico::Download | Ico::System => t.accent,
        Ico::Picture | Ico::Folder => t.kontext[1],
        Ico::Music => t.kontext[0],
        Ico::Home | Ico::Trash | Ico::File => t.muted,
        Ico::Pc | Ico::Doc | Ico::Drive | Ico::Stick | Ico::Program => t.text,
    }
}

/// A pen on the 24-unit box `b` (physical px), stroke `sw` units wide.
struct Pen<'a> {
    c: &'a mut Canvas,
    x: f32,
    y: f32,
    u: f32,
    sw: f32,
    col: Rgba,
}

impl Pen<'_> {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.u, self.y + y * self.u)
    }
    fn path(&mut self, pts: &[(f32, f32)]) {
        let w = self.sw * self.u;
        for s in pts.windows(2) {
            let (a, b) = (self.p(s[0].0, s[0].1), self.p(s[1].0, s[1].1));
            self.c.line(a, b, w, self.col);
        }
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let half = self.sw / 2.0;
        let b = Box2 { x: self.x + (x - half) * self.u, y: self.y + (y - half) * self.u, w: (w + self.sw) * self.u, h: (h + self.sw) * self.u };
        self.c.rrect_line(b, (r + half) * self.u, self.sw * self.u, self.col);
    }
    fn circle(&mut self, cx: f32, cy: f32, r: f32) {
        let (x, y) = self.p(cx, cy);
        self.c.ring(x, y, r * self.u, self.sw * self.u, self.col);
    }
    fn dot(&mut self, cx: f32, cy: f32) {
        let (x, y) = self.p(cx, cy);
        self.c.disc(x, y, self.sw * self.u / 2.0, self.col);
    }
}

/// Draws `s` in the square `b` (physical px) with SVG stroke width `sw` (units of 24).
pub fn draw(c: &mut Canvas, s: Shape, b: Box2, sw: f32, col: Rgba) {
    let size = b.w.min(b.h);
    let mut p = Pen { x: b.x + (b.w - size) / 2.0, y: b.y + (b.h - size) / 2.0, u: size / 24.0, sw, col, c };
    match s {
        Shape::Ico(i) => ico(&mut p, i),
        Shape::Plus => {
            p.path(&[(12.0, 5.0), (12.0, 19.0)]);
            p.path(&[(5.0, 12.0), (19.0, 12.0)]);
        }
        Shape::Cut => {
            p.circle(6.0, 17.0, 3.0);
            p.circle(18.0, 17.0, 3.0);
            p.path(&[(8.5, 15.0), (18.0, 3.0)]);
            p.path(&[(15.5, 15.0), (6.0, 3.0)]);
        }
        Shape::Copy => {
            p.rect(8.0, 8.0, 12.0, 12.0, 2.0);
            p.path(&[(16.0, 8.0), (16.0, 6.0), (15.4, 4.6), (14.0, 4.0), (6.0, 4.0), (4.6, 4.6), (4.0, 6.0), (4.0, 14.0), (4.6, 15.4), (6.0, 16.0), (8.0, 16.0)]);
        }
        Shape::Paste => {
            p.rect(5.0, 4.0, 14.0, 17.0, 2.0);
            p.path(&[(9.0, 4.0), (9.0, 3.0), (15.0, 3.0), (15.0, 4.0)]);
            p.path(&[(9.0, 11.0), (15.0, 11.0)]);
            p.path(&[(9.0, 15.0), (13.0, 15.0)]);
        }
        Shape::Rename => p.path(&[(4.0, 20.0), (8.0, 20.0), (19.0, 9.0), (15.0, 5.0), (4.0, 16.0), (4.0, 20.0)]),
        Shape::Sort => {
            p.path(&[(7.0, 4.0), (7.0, 20.0)]);
            p.path(&[(3.0, 16.0), (7.0, 20.0), (11.0, 16.0)]);
            p.path(&[(17.0, 20.0), (17.0, 4.0)]);
            p.path(&[(13.0, 8.0), (17.0, 4.0), (21.0, 8.0)]);
        }
        Shape::Grid => {
            for (x, y) in [(3.0, 3.0), (14.0, 3.0), (3.0, 14.0), (14.0, 14.0)] {
                p.rect(x, y, 7.0, 7.0, 1.5);
            }
        }
        Shape::List => {
            for y in [6.0, 12.0, 18.0] {
                p.path(&[(4.0, y), (20.0, y)]);
            }
        }
        Shape::Info => {
            p.circle(12.0, 12.0, 9.0);
            p.path(&[(12.0, 11.0), (12.0, 17.0)]);
            p.dot(12.0, 7.75);
        }
        Shape::Back => {
            p.path(&[(19.0, 12.0), (5.0, 12.0)]);
            p.path(&[(11.0, 6.0), (5.0, 12.0), (11.0, 18.0)]);
        }
        Shape::Forward => {
            p.path(&[(5.0, 12.0), (19.0, 12.0)]);
            p.path(&[(13.0, 6.0), (19.0, 12.0), (13.0, 18.0)]);
        }
        Shape::Up => {
            p.path(&[(12.0, 19.0), (12.0, 5.0)]);
            p.path(&[(6.0, 11.0), (12.0, 5.0), (18.0, 11.0)]);
        }
        Shape::Refresh => {
            // `M20 12a8 8 0 1 1-2.4-5.7`: from three o'clock clockwise round to about 44 degrees past twelve.
            let (cx, cy) = p.p(12.0, 12.0);
            let r = 8.0 * p.u;
            let quarter = std::f32::consts::FRAC_PI_2 * r;
            let on = (360.0f32 - 46.0).to_radians() * r;
            let circ = std::f32::consts::TAU * r;
            p.c.arc(cx, cy, r, p.sw * p.u, Some((on, circ - on, quarter)), p.col);
            p.path(&[(20.0, 4.0), (20.0, 9.0), (15.0, 9.0)]);
        }
        Shape::Search => {
            p.circle(11.0, 11.0, 7.0);
            p.path(&[(20.0, 20.0), (16.0, 16.0)]);
        }
        Shape::Chevron => p.path(&[(4.8, 8.4), (12.0, 15.6), (19.2, 8.4)]),
        Shape::Open => {
            p.path(&[(14.0, 4.0), (20.0, 4.0), (20.0, 10.0)]);
            p.path(&[(20.0, 4.0), (11.0, 13.0)]);
            p.path(&[(18.0, 14.0), (18.0, 19.0), (17.0, 20.0), (5.0, 20.0), (4.0, 19.0), (4.0, 7.0), (5.0, 6.0), (10.0, 6.0)]);
        }
        Shape::Path => {
            for y in [7.0, 12.0, 17.0] {
                p.path(&[(9.0, y), (20.0, y)]);
                p.dot(4.0, y);
            }
        }
        Shape::Check => p.path(&[(4.0, 12.0), (9.0, 17.0), (20.0, 6.0)]),
        Shape::Compare => {
            p.rect(3.0, 5.0, 8.0, 14.0, 1.5);
            p.rect(13.0, 5.0, 8.0, 14.0, 1.5);
        }
        Shape::Eject => {
            p.path(&[(5.0, 15.0), (12.0, 7.0), (19.0, 15.0), (5.0, 15.0)]);
            p.path(&[(5.0, 19.0), (19.0, 19.0)]);
        }
        Shape::Split => {
            p.rect(3.0, 4.0, 18.0, 16.0, 2.0);
            p.path(&[(12.0, 4.0), (12.0, 20.0)]);
        }
        Shape::Compact => {
            for y in [6.0, 12.0, 18.0] {
                p.path(&[(4.0, y), (10.0, y)]);
                p.path(&[(14.0, y), (20.0, y)]);
            }
        }
        Shape::Lines => {
            for y in [7.0, 12.0, 17.0] {
                p.path(&[(4.0, y), (20.0, y)]);
            }
        }
        Shape::Eye => {
            p.path(&[(2.0, 12.0), (5.0, 8.0), (8.5, 5.8), (12.0, 5.0), (15.5, 5.8), (19.0, 8.0), (22.0, 12.0), (19.0, 16.0), (15.5, 18.2), (12.0, 19.0), (8.5, 18.2), (5.0, 16.0), (2.0, 12.0)]);
            p.circle(12.0, 12.0, 3.0);
        }
        Shape::Root => {
            p.path(&[(12.0, 3.0), (12.0, 9.0)]);
            p.path(&[(12.0, 9.0), (6.0, 14.0), (6.0, 20.0)]);
            p.path(&[(12.0, 9.0), (18.0, 14.0), (18.0, 20.0)]);
        }
    }
}

fn ico(p: &mut Pen, i: Ico) {
    match i {
        Ico::Pc => {
            p.rect(3.0, 4.0, 18.0, 12.0, 2.0);
            p.path(&[(8.0, 20.0), (16.0, 20.0)]);
            p.path(&[(12.0, 16.0), (12.0, 20.0)]);
        }
        Ico::Home => p.path(&[(3.0, 11.0), (12.0, 4.0), (21.0, 11.0), (21.0, 20.0), (20.0, 21.0), (15.0, 21.0), (15.0, 15.0), (9.0, 15.0), (9.0, 21.0), (4.0, 21.0), (3.0, 20.0), (3.0, 11.0)]),
        Ico::Desktop => p.rect(3.0, 4.0, 18.0, 13.0, 2.0),
        Ico::Download => {
            p.path(&[(12.0, 4.0), (12.0, 15.0)]);
            p.path(&[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)]);
            p.path(&[(5.0, 20.0), (19.0, 20.0)]);
        }
        Ico::Doc => {
            file(p);
            p.path(&[(9.0, 13.0), (15.0, 13.0)]);
            p.path(&[(9.0, 17.0), (15.0, 17.0)]);
        }
        Ico::File => file(p),
        Ico::Picture | Ico::Image => {
            p.rect(3.0, 5.0, 18.0, 14.0, 2.0);
            p.circle(9.0, 10.0, 1.8);
            p.path(&[(21.0, 16.0), (16.0, 11.0), (8.0, 19.0)]);
        }
        Ico::Music => {
            p.path(&[(9.0, 18.0), (9.0, 5.0), (20.0, 3.0), (20.0, 16.0)]);
            p.circle(6.0, 18.0, 3.0);
            p.circle(17.0, 16.0, 3.0);
        }
        Ico::Video => {
            p.rect(3.0, 5.0, 14.0, 14.0, 2.0);
            p.path(&[(17.0, 10.0), (21.0, 7.0), (21.0, 17.0), (17.0, 14.0)]);
        }
        Ico::Drive | Ico::System => {
            p.rect(3.0, 8.0, 18.0, 9.0, 2.0);
            p.dot(7.0, 12.5);
            p.path(&[(11.0, 12.5), (17.0, 12.5)]);
            if i == Ico::System {
                p.path(&[(8.0, 4.5), (9.5, 6.0), (12.0, 3.5)]);
            }
        }
        Ico::Stick => {
            p.rect(8.0, 3.0, 8.0, 6.0, 0.0);
            p.path(&[(6.0, 9.0), (18.0, 9.0), (18.0, 20.0), (17.0, 21.0), (7.0, 21.0), (6.0, 20.0), (6.0, 9.0)]);
            p.dot(10.0, 5.5);
            p.dot(14.0, 5.5);
        }
        Ico::Trash => {
            p.path(&[(4.0, 7.0), (20.0, 7.0)]);
            p.path(&[(10.0, 11.0), (10.0, 17.0)]);
            p.path(&[(14.0, 11.0), (14.0, 17.0)]);
            p.path(&[(6.0, 7.0), (7.0, 20.0), (17.0, 20.0), (18.0, 7.0)]);
            p.path(&[(9.0, 7.0), (9.0, 4.0), (15.0, 4.0), (15.0, 7.0)]);
        }
        Ico::Folder => p.path(&[(3.0, 6.0), (4.0, 5.0), (9.0, 5.0), (11.0, 7.0), (20.0, 7.0), (21.0, 8.0), (21.0, 18.0), (20.0, 19.0), (4.0, 19.0), (3.0, 18.0), (3.0, 6.0)]),
        Ico::Program => {
            p.rect(3.0, 4.0, 18.0, 16.0, 2.0);
            p.path(&[(3.0, 8.5), (21.0, 8.5)]);
        }
    }
}

/// A page of paper with its folded corner (`M6 3h8l4 4v14H6z M14 3v4h4`).
fn file(p: &mut Pen) {
    p.path(&[(6.0, 3.0), (14.0, 3.0), (18.0, 7.0), (18.0, 21.0), (6.0, 21.0), (6.0, 3.0)]);
    p.path(&[(14.0, 3.0), (14.0, 7.0), (18.0, 7.0)]);
}

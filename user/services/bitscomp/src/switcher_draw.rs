//! The look of a Windows room's Alt+Tab strip (switcher.rs): the panel in the Feld's and the library's language
//! (plan/spec/desktop-v2: the panel colour, the accent's ring), a cell per window with its program's icon from the
//! library (else the letter tile) and its title cut to the cell, the window switched to on the accent's soft ground
//! and ringed in the accent, its whole title in the head. Drawn in the library's paint layer (Alt+Tab closes the
//! library, the Feld and rewind first). One cached image.

use smithay::backend::renderer::element::memory::MemoryRenderBuffer;

use crate::canvas::Canvas;
use crate::chrome_draw::Px;
use crate::header::px_rect;
use crate::layout::Rect;
use crate::library::Icon;
use crate::render::{CompElement, CompRenderer};
use crate::state::App;
use crate::switcher::{self, Geo};
use crate::text::{Family, Weight};
use crate::theme::{Theme, alpha};

#[derive(Clone, Debug, PartialEq)]
struct Cell {
    rect: Rect,
    title: String,
    icon: Icon,
    pick: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Look {
    g: Geo,
    head: String,
    cells: Vec<Cell>,
    theme: u64,
}

#[derive(Default)]
pub struct Images {
    panel: Option<(Look, MemoryRenderBuffer)>,
}

fn draw(l: &Look, t: &Theme) -> Canvas {
    let p = Px::new(l.g.panel, t.scale);
    let (w, h) = p.size();
    let k = t.board as f32;
    let one = k.max(1.0);
    let mut c = Canvas::new(w, h);
    let panel = p.b(l.g.panel);
    let rad = 24.0 * k;
    c.rrect(panel, rad, t.panel);
    c.rrect_line(panel, rad, one, alpha(t.accent, 0.4));
    let head = if l.cells.is_empty() { switcher::EMPTY } else { &l.head };
    c.text_mid(&t.bfont(Family::Ui, 17.0, Weight::SemiBold), p.r(l.g.head), head, if l.cells.is_empty() { t.muted } else { t.text });
    for cell in &l.cells {
        draw_cell(&mut c, &p, cell, t);
    }
    c
}

fn draw_cell(c: &mut Canvas, p: &Px, cell: &Cell, t: &Theme) {
    let k = t.board as f32;
    let b = p.b(cell.rect);
    let rad = 16.0 * k;
    if cell.pick {
        c.rrect(b, rad, t.accent_soft);
        c.rrect_line(b, rad, 2.0 * k, t.accent);
    }
    let side = t.bl(72.0);
    let r = cell.rect;
    let icon = p.r(Rect { x: r.x + (r.w - side) / 2, y: r.y + t.bl(20.0), w: side, h: side });
    crate::library_draw::icon(c, &cell.icon, &cell.title, icon, &t.bfont(Family::Display, 52.0, Weight::SemiBold), t);
    let name = Rect { x: r.x + t.bl(10.0), y: r.y + t.bl(20.0) + side + t.bl(12.0), w: r.w - t.bl(20.0), h: t.bl(24.0) };
    let weight = if cell.pick { Weight::SemiBold } else { Weight::Medium };
    c.text_mid(&t.bfont(Family::Ui, 14.0, weight), p.r(name), &cell.title, t.text);
}

/// A window's title for the strip: its title, else its program's name, else "Fenster".
fn title_of(app_id: &str, title: &str) -> String {
    [title, app_id].into_iter().map(str::trim).find(|s| !s.is_empty()).unwrap_or(switcher::UNNAMED).to_string()
}

fn look(app: &App) -> Look {
    let (list, at) = app.ws.switch_list();
    let g = switcher::geo(app.area_full(), list.len(), at, &app.theme);
    let cells: Vec<Cell> = g
        .cells
        .iter()
        .map(|(i, rect)| {
            let (app_id, title) = crate::ctl::names(list[*i]);
            let title = title_of(&app_id, &title);
            let icon = app.library.by_address(&crate::address::of_window(&app_id)).map_or_else(|| Icon::Fallback(crate::library::letter(&title)), |e| e.icon.clone());
            Cell { rect: *rect, title, icon, pick: at == Some(*i) }
        })
        .collect();
    let head = cells.iter().find(|c| c.pick).map_or_else(String::new, |c| c.title.clone());
    Look { g, head, cells, theme: app.theme_gen }
}

/// The strip's elements, topmost first; none while it is not shown.
pub fn elements<R: CompRenderer>(app: &mut App, renderer: &mut R) -> Vec<CompElement<R>> {
    if !app.switcher_shown() {
        app.switcher.images.panel = None;
        return Vec::new();
    }
    let t = app.theme.clone();
    let l = look(app);
    let im = &mut app.switcher.images;
    if im.panel.as_ref().is_none_or(|(o, _)| *o != l) {
        im.panel = Some((l.clone(), draw(&l, &t).into_buffer()));
    }
    let buf = &im.panel.as_ref().unwrap().1;
    let p = px_rect(l.g.panel, t.scale);
    crate::deco::image(renderer, buf, l.g.panel, (p.w, p.h), t.scale).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picked_cell_is_ringed_in_the_accent_and_every_text_has_its_glyphs() {
        for dark in [true, false] {
            let mut t = Theme::default();
            t.dark = dark;
            let g = switcher::geo(Rect { x: 0, y: 0, w: 2560, h: 1440 }, 3, Some(1), &t);
            let cells = g.cells.iter().map(|(i, r)| Cell { rect: *r, title: format!("Fenster {i}"), icon: Icon::Fallback('N'), pick: *i == 1 }).collect();
            let l = Look { g: g.clone(), head: "Fenster 1".into(), cells, theme: 0 };
            let c = draw(&l, &t);
            let p = Px::new(g.panel, t.scale);
            let picked = p.r(g.cells[1].1);
            let edge = (picked.y..picked.y + picked.h).any(|y| c.pixel(picked.x + 1, y) == crate::canvas::pack(t.accent));
            assert!(edge, "the picked cell's ring is the accent");
            let other = p.r(g.cells[0].1);
            assert_ne!(c.pixel(other.x + 2, other.y + other.h / 2), crate::canvas::pack(t.accent_soft), "only the picked cell has the soft ground");
        }
        let ui = Theme::default().bfont(Family::Ui, 17.0, Weight::SemiBold);
        for s in [switcher::EMPTY, switcher::UNNAMED, "Unbenannt - Editor"] {
            assert!(s.chars().all(|c| c == ' ' || ui.draws(c)), "{s}");
        }
        assert_eq!(title_of("notepad.exe", ""), "notepad.exe");
        assert_eq!(title_of("", "  "), switcher::UNNAMED);
        assert_eq!(title_of("foot", "Terminal"), "Terminal");
    }
}

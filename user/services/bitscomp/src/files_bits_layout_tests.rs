//! Wave 61: the BitsOS look's layout against the approved draft's numbers (plan/spec/dateiansicht-bitsos/project)
//! and its hit boxes: every control of the three boards lies inside the content, none overlaps another of its
//! row, and a point in each one's middle hits it; at the Mini-PC's 2560x1440 at 125 % and at other scales.

use super::*;
use crate::files_bits_layout_panes::Head;
use crate::files_bits_test_fix as fix;
use crate::files_look::{Btn, Col};
use crate::files_test_fix::{geo_at, logical};

fn check(l: &BitsLook, what: &str) {
    let lay = fix::laid(l);
    let (w, h) = crate::files_layout::design_size(l.size, &Metrics::new(&l.geo));
    let all = fix::boxes(l, &lay);
    assert!(all.len() > 10, "{what}: {} boxes", all.len());
    let floats: Vec<R> = lay
        .floats
        .menus
        .iter()
        .map(|m| m.r)
        .chain(lay.card.iter().map(|c| c.r))
        .chain(lay.complete.iter().map(|c| c.0))
        .collect();
    for (row, hh, r) in &all {
        assert!(r.w > 0.0 && r.h > 0.0, "{what}: {hh:?} is empty");
        assert!(
            r.x >= -0.01 && r.y >= -0.01 && r.right() <= w + 0.01 && r.bottom() <= h + 0.01,
            "{what}: {hh:?} {r:?} outside {w}x{h}"
        );
        for (row2, h2, r2) in &all {
            if row == row2 && hh != h2 {
                assert!(!r.meets(r2), "{what}: {hh:?} {r:?} overlaps {h2:?} {r2:?}");
            }
        }
        let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let covered =
            !matches!(*row, "menu" | "submenu" | "card" | "complete") && floats.iter().any(|f| f.contains(x, y));
        if !covered && !(l.dim && *row != "card") {
            assert_eq!(lay.hit(l, x, y), Some(*hh), "{what}: the middle of {hh:?} {r:?}");
        }
    }
    let bar = lay.areas.bar;
    for (_, hh, r) in all.iter().filter(|(row, _, _)| *row == "bar") {
        assert!(r.y >= bar.y && r.bottom() <= bar.bottom(), "{what}: {hh:?} inside the tool row");
    }
}

/// The content's size in design px: the draft's 1600x856 as the logical px round it.
fn size_of(l: &BitsLook) -> (f32, f32) {
    let (w, h) = crate::files_layout::design_size(l.size, &Metrics::new(&l.geo));
    assert!((w - 1600.0).abs() < 1.0 && (h - 856.0).abs() < 1.0, "the draft's size: {w}x{h}");
    (w, h)
}

fn at(mut v: crate::files_model::View, g: &crate::files_wire::Geo, size: (i32, i32)) -> BitsLook {
    v.geo = Some(g.clone());
    v.size = size;
    v.bits_look().expect("a look")
}

/// The three boards at the Mini-PC's size (the draft's window), at 100 % and 150 % of a 1920x1080 output, and in
/// a small window.
#[test]
fn every_control_of_the_three_boards_is_inside_its_row_and_hit() {
    let g = fix::view().geo.unwrap();
    let draft = crate::files_test_fix::board_size(&g);
    let mut job = fix::split_view();
    fix::copying(&mut job);
    for (name, g, size) in [
        ("draft", g.clone(), draft),
        ("1080p 100 %", geo_at(1.0), logical(&geo_at(1.0), 1600.0, 856.0)),
        ("1080p 150 %", geo_at(1.5), logical(&geo_at(1.5), 1300.0, 720.0)),
        ("small", g.clone(), logical(&g, 1100.0, 700.0)),
    ] {
        check(&at(fix::view(), &g, size), &format!("Main {name}"));
        check(&at(fix::split_view(), &g, size), &format!("Geteilt {name}"));
        check(&at(fix::tree_view(), &g, size), &format!("Baum {name}"));
        let mut v = fix::split_view();
        fix::copying(&mut v);
        check(&at(v, &g, size), &format!("Geteilt with the card {name}"));
        let mut v = fix::view();
        v.open_menu(crate::files_menu::Kind::Item, (600.0, 300.0));
        check(&at(v, &g, size), &format!("Main with a menu {name}"));
    }
}

/// Main.dc.html's numbers: the tool row 58, the places 256 (rows 32, "Orte" first, Geräte with their 70 high rows
/// and the stick's eject 28), the information panel 300 at the right, the status line 38 with its slider of 120, the
/// view switch 120x40 of three 36x32, the address from 108; the icons 132 wide from 20 in, 18 down.
#[test]
fn the_main_boards_numbers() {
    let l = fix::view().bits_look().unwrap();
    let lay = fix::laid(&l);
    let (w, h) = size_of(&l);
    assert_eq!((lay.areas.bar.h, lay.areas.left.unwrap().w, lay.info.as_ref().unwrap().r.w), (58.0, 256.0, 300.0));
    assert_eq!(lay.areas.status.unwrap(), R::new(0.0, h - 38.0, w, 38.0));
    assert_eq!(lay.info.as_ref().unwrap().r.x, w - 300.0);
    let (group, buttons) = lay.switch.unwrap();
    assert_eq!((group.w, group.h, buttons[0].1.w, buttons[0].1.h), (120.0, 40.0, 36.0, 32.0));
    assert_eq!(buttons.map(|(m, _)| m), [Mode::Icons, Mode::Tiles, Mode::Details]);
    let a = lay.address.as_ref().unwrap();
    assert_eq!((a.r.x, a.r.h), (108.0, 40.0));
    assert_eq!(lay.places[0].r.h, 32.0);
    assert_eq!(lay.places[0].r.y, 58.0 + 14.0 + 20.0 + 2.0, "under the label Orte");
    let stick = lay.places.iter().find(|p| p.eject.is_some()).expect("the stick's eject");
    assert_eq!((stick.r.h, stick.eject.unwrap().w), (70.0, 28.0));
    assert_eq!(lay.bar.as_ref().unwrap().slider.unwrap().1.w, 120.0);
    let p = &lay.panes[0];
    // The board's cell is 126 high with one name line of 20; two lines of 18 make it 142 (Georg 28.11.).
    assert_eq!((p.grid.cell_w, p.grid.cell_h, p.grid.gap_x), (132.0, 126.0 - 20.0 + 36.0, 6.0));
    assert_eq!(p.grid.cell(0, 0.0), R::new(256.0 + 20.0, 58.0 + 18.0, 132.0, 142.0));
}

/// Geteilt.dc.html's numbers: the tool row 52 without an address, the places 220, two panes of one width with
/// their crumb bars 44 and status lines 34, the hint line 30, the details' columns 130 and 110 after the name, the
/// active pane's "aktiv" and the card 440 wide at right 24, bottom 54 of the body.
#[test]
fn the_split_boards_numbers() {
    let mut v = fix::split_view();
    fix::copying(&mut v);
    let l = v.bits_look().unwrap();
    let lay = fix::laid(&l);
    let (w, h) = size_of(&l);
    assert!(lay.address.is_none());
    assert_eq!((lay.areas.bar.h, lay.areas.left.unwrap().w, lay.areas.foot.unwrap().h), (52.0, 220.0, 30.0));
    let (a, b) = (lay.panes[0].r, lay.panes[1].r);
    assert_eq!(a.w, b.w);
    assert_eq!(b.x, a.right() + 1.0);
    assert_eq!((lay.panes[0].crumb_bar.unwrap().h, lay.panes[0].status.unwrap().h), (44.0, 34.0));
    let (head, cols) = lay.panes[0].head.as_ref().unwrap();
    assert_eq!(head.h, 30.0);
    assert_eq!(
        cols.iter().map(|(h, r)| (*h, r.w)).skip(1).collect::<Vec<_>>(),
        [(Head::Col(Col::Date), 130.0), (Head::Col(Col::Size), 110.0)]
    );
    assert!(lay.active_label.unwrap().right() <= a.right() - 10.0 + 0.01);
    let card = lay.card.as_ref().unwrap();
    assert_eq!((card.r.w, card.r.right(), card.r.bottom()), (440.0, w - 24.0, h - 30.0 - 54.0));
    assert_eq!(card.buttons.iter().map(|(b, _)| *b).collect::<Vec<_>>(), [Btn::Pause, Btn::Cancel]);
    assert_eq!(lay.panes[1].grid.cell_w, 108.0, "a pane's icons are 108 wide");
    assert!(lay.places.iter().all(|p| p.r.h == 32.0 && p.eject.is_none()), "the split view's places: rows of 32");
    let Left::Places(rows) = &l.left else { panic!("the places panel") };
    let ringed: Vec<&str> = rows.iter().filter(|r| r.other).map(|r| r.text.as_str()).collect();
    assert_eq!(ringed, ["USB-Stick"], "the other pane's place (USB-Stick › Sicherung) is ringed");
    assert_eq!(rows.iter().filter(|r| r.selected).map(|r| r.text.as_str()).collect::<Vec<_>>(), ["Downloads"]);
}

/// Baum.dc.html's numbers: the tree 300 wide with rows of 28 one apart, indented 16 a level, the marks 24 high
/// and the text + 14 wide, no information panel; the details' head 34 high 8 in with the rights column 150; the
/// completion 360 wide at 112, 52.
#[test]
fn the_tree_boards_numbers() {
    let l = fix::tree_view().bits_look().unwrap();
    let lay = fix::laid(&l);
    assert_eq!(lay.areas.left.unwrap().w, 300.0);
    assert!(lay.info.is_none());
    let t = lay.tree.as_ref().unwrap();
    assert_eq!(t.rows[1].y - t.rows[0].y, 29.0);
    assert_eq!(t.rows[0].h, 28.0);
    assert_eq!(crate::files_bits_layout::twist(t.rows[0], 2).x - crate::files_bits_layout::twist(t.rows[0], 1).x, 16.0);
    let tag = crate::files_bits_layout::tree_tag(t.rows[1], 50.0);
    assert_eq!((tag.w, tag.h, t.rows[1].right() - tag.right()), (64.0, 24.0, 8.0), "the mark: 24 high, text + 14");
    assert_eq!(tag.y - t.rows[1].y, 2.0, "the mark in the row's middle");
    let (head, cols) = lay.panes[0].head.as_ref().unwrap();
    assert_eq!((head.x - lay.panes[0].r.x, head.h), (8.0, 34.0));
    assert_eq!(cols.last().map(|(h, r)| (*h, r.w)), Some((Head::Rights, 150.0)));
    let (c, rows) = lay.complete.as_ref().unwrap();
    assert_eq!((c.x, c.y, c.w), (112.0, 52.0, 360.0));
    assert_eq!(rows.iter().map(|r| r.h).collect::<Vec<_>>(), [30.0, 30.0]);
}

/// The slider's five steps lie along its track; a point at its ends gives 1 and 5.
#[test]
fn the_sliders_steps() {
    let t = R::new(100.0, 0.0, 120.0, 38.0);
    assert_eq!((step_at(t, 100.0), step_at(t, 160.0), step_at(t, 219.0)), (1, 3, 5));
}

/// Georg 28.11.: a long name under its icon takes a second line as in Dolphin; a short one leaves the second line
/// empty (the drawn pixels of the cell's name band, the item not selected)
#[test]
fn a_long_name_takes_two_lines_under_its_icon() {
    let t = crate::theme::test_theme();
    let mut v = fix::bare();
    let d = format!("{}/Bilder", fix::HOME);
    let entries = vec![crate::files_test_fix::entry(&d, "Hafen.jpg", false, 7), crate::files_test_fix::entry(&d, "Urlaub am Meer mit der ganzen Familie.jpg", false, 7)];
    fix::list(&mut v, &d, entries);
    v.sel.clear();
    let l = v.bits_look().unwrap();
    let lay = fix::laid(&l);
    let m = Metrics::new(&l.geo);
    let px = crate::header::px_rect(crate::layout::Rect { x: 0, y: 0, w: l.size.0, h: l.size.1 }, t.scale);
    let c = crate::files_bits_draw::draw(&l, &lay, &t, &m, &Default::default(), (px.w, px.h));
    let k = l.geo.board as f32;
    let names: Vec<&str> = l.panes[0].items.items.iter().map(|i| i.name.as_str()).collect();
    let line = crate::files_bits_layout_panes::NAME_LINE;
    // The second line's band of item `i`: under the picture (thumb 78, gap 8) and the first line.
    let inked = |i: usize| {
        let r = lay.panes[0].grid.cell(i, 0.0);
        let y0 = r.y + 10.0 + 78.0 + 8.0 + line;
        let mut n = 0;
        for y in (y0 * k) as i32 + 2..((y0 + line) * k) as i32 - 2 {
            for x in ((r.x + 10.0) * k) as i32..((r.right() - 10.0) * k) as i32 {
                n += usize::from(c.pixel(x, y) != crate::canvas::pack(t.bg));
            }
        }
        n
    };
    let long = names.iter().position(|n| n.starts_with("Urlaub")).unwrap();
    let short = names.iter().position(|n| *n == "Hafen.jpg").unwrap();
    assert!(inked(long) > 20, "the long name's second line is drawn");
    assert_eq!(inked(short), 0, "a short name keeps one line");
}

fn many(n: usize) -> crate::files_model::View {
    let mut v = fix::bare();
    let d = format!("{}/Bilder", fix::HOME);
    let entries = (0..n).map(|i| crate::files_test_fix::entry(&d, &format!("Datei {i:03}.txt"), false, 7)).collect();
    fix::list(&mut v, &d, entries);
    v.set_mode(crate::files_look::Mode::Tiles);
    v.sel.clear();
    v
}

/// Georg 28.11.: Kompakt fills each column top to bottom, then the next to the right, and scrolls sideways: the
/// cells, the items on screen, the scroll that shows one, how far it scrolls, the bar at the bottom; fewer items
/// than one column holds do not scroll
#[test]
fn kompakt_fills_columns_and_scrolls_sideways() {
    use crate::files_layout_body::Flow;
    let v = many(100);
    let g = v.bits_grid().expect("the grid");
    assert_eq!(g.flow, Flow::Columns);
    let rows = g.per_line();
    assert!(rows > 3 && rows < 100, "{rows} to a column");
    assert_eq!(rows, ((g.view.bottom() - g.pad_bottom - g.top + 2.0) / 36.0).floor() as usize, "as many 34 + 2 rows as fit");
    let (a, b, next) = (g.cell(0, 0.0), g.cell(1, 0.0), g.cell(rows, 0.0));
    assert_eq!((b.x, b.y), (a.x, a.y + 36.0), "the second under the first");
    assert_eq!((next.x, next.y), (a.x + g.cell_w + g.gap_x, a.y), "a column's last is followed by the next column's top");
    assert!(g.cell(rows - 1, 0.0).bottom() <= g.view.bottom(), "a whole column fits");
    let cols = 100usize.div_ceil(rows);
    let max = g.max_scroll(100);
    assert!((max - (g.pad_x + cols as f32 * (g.cell_w + g.gap_x) - g.gap_x + g.pad_x - g.view.w)).abs() < 0.01, "{max}");
    let (first, n) = g.visible(100, 0.0);
    assert_eq!(first, 0);
    assert_eq!(n % rows, 0, "whole columns");
    assert!(g.cell(first + n - 1, 0.0).x < g.view.right() && g.cell(first + n, 0.0).x >= g.view.right(), "the columns on screen");
    let (first, _) = g.visible(100, max);
    assert_eq!(first % rows, 0);
    assert!(g.cell(first, max).right() > g.view.x && (first == 0 || g.cell(first - 1, max).right() <= g.view.x));
    let s = g.reveal(99, 0.0, 100);
    assert!((g.cell(99, s).right() - g.view.right()).abs() < 0.01 && s <= max, "the last item whole at the right edge (as rows leave the padding under the last)");
    assert_eq!(g.reveal(0, s, 100), 0.0, "back to the first column");
    let bar = g.thumb(100, max / 2.0).expect("a bar while it does not fit");
    assert!((bar.bottom() - (g.view.bottom() - 3.0)).abs() < 0.01 && bar.h == 4.0 && bar.x > g.view.x && bar.right() < g.view.right());
    assert_eq!(g.steps(), (1, rows as isize), "Pfeil runter one item, Pfeil rechts a column");
    let few = many(rows - 1);
    let g = few.bits_grid().unwrap();
    assert_eq!((g.max_scroll(rows - 1), g.thumb(rows - 1, 0.0)), (0.0, None), "one column: nothing to scroll");
}

/// In Kompakt the arrows walk down a column and on into the next one, Pfeil rechts and links a whole column, the
/// page keys the columns on screen; the wheel scrolls sideways (a notch of three steps a column) and stops at the
/// ends; the focused item stays on screen
#[test]
fn kompakt_keys_and_wheel_go_by_columns() {
    use smithay::input::keyboard::Keysym as K;
    let mut v = many(100);
    let g = v.bits_grid().unwrap();
    let rows = g.per_line();
    let focus = |v: &crate::files_model::View| v.names().iter().position(|n| Some(*n) == v.sel.focus.as_deref()).expect("a focus");
    fix::key(&mut v, K::Down, Default::default());
    assert_eq!(focus(&v), 0, "the first press takes the first item");
    fix::key(&mut v, K::Down, Default::default());
    assert_eq!(focus(&v), 1);
    fix::key(&mut v, K::Right, Default::default());
    assert_eq!(focus(&v), 1 + rows, "a column to the right, the same row");
    fix::key(&mut v, K::Left, Default::default());
    assert_eq!(focus(&v), 1);
    for _ in 0..rows - 1 {
        fix::key(&mut v, K::Down, Default::default());
    }
    assert_eq!(focus(&v), rows, "down past a column's end: the next column's top");
    fix::key(&mut v, K::End, Default::default());
    assert_eq!(focus(&v), 99);
    let g = v.bits_grid().unwrap();
    assert!((g.cell(99, v.scroll).right() - g.view.right()).abs() < 0.01, "the last item scrolled into view: {}", v.scroll);
    fix::key(&mut v, K::Home, Default::default());
    assert_eq!((focus(&v), v.scroll), (0, 0.0));
    fix::key(&mut v, K::Page_Down, Default::default());
    assert_eq!(focus(&v) as isize, g.page());
    assert_eq!(g.page() % rows as isize, 0, "whole columns");
    let mut v = many(400);
    let g = v.bits_grid().unwrap();
    v.wheel(3.0);
    assert!((v.scroll - (g.cell_w + g.gap_x)).abs() < 0.01, "a notch: one column sideways: {}", v.scroll);
    v.wheel(10_000.0);
    assert_eq!(v.scroll, g.max_scroll(400));
    v.wheel(-10_000.0);
    assert_eq!(v.scroll, 0.0);
}

//! Wave 60: the file view's layout against the approved draft's numbers (plan/spec/dateiansicht/project) and its hit
//! boxes: every control of the three boards lies inside the content and inside its own row, none overlaps another
//! of its row, and a point in each one's middle hits it; at the Mini-PC's 2560x1440 at 125 % and at another size
//! and scale.

use std::path::PathBuf;

use super::*;
use crate::files_look::{Btn, Col, Content, Hit, Look, Mode, Tool};
use crate::files_menu::Kind;
use crate::files_model::Place;
use crate::files_test_fix as fix;

fn laid(l: &Look) -> Layout {
    layout(l, &Metrics::new(&l.geo))
}

/// The rules every look keeps: inside the content, no overlap within a row, the middle hits the box (what lies
/// under a floating panel is the panel's, so only boxes not covered by one are asked).
fn check(l: &Look, what: &str) {
    let lay = laid(l);
    let content = R::new(0.0, 0.0, lay.w, crate::files_layout::design_size(l.size, &Metrics::new(&l.geo)).1);
    let all = fix::boxes(&lay);
    assert!(!all.is_empty(), "{what}");
    let floats: Vec<R> = lay.floats.menus.iter().map(|m| m.r).chain(lay.floats.copy.iter().map(|c| c.r)).chain(lay.floats.props.iter().map(|p| p.r)).collect();
    for (row, h, r) in &all {
        assert!(r.w > 0.0 && r.h > 0.0, "{what}: {h:?} is empty");
        assert!(r.x >= -0.01 && r.y >= -0.01 && r.right() <= content.w + 0.01 && r.bottom() <= content.h + 0.01, "{what}: {h:?} {r:?} outside {content:?}");
        for (row2, h2, r2) in &all {
            if row == row2 && h != h2 {
                assert!(!r.meets(r2), "{what}: {h:?} {r:?} overlaps {h2:?} {r2:?}");
            }
        }
        let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let covered = !matches!(row, &"menu" | &"submenu" | &"copy" | &"props") && floats.iter().any(|f| f.contains(x, y));
        if !covered && !(l.dim && !matches!(row, &"copy")) {
            assert_eq!(lay.hit(l, x, y), Some(*h), "{what}: the middle of {h:?} {r:?}");
        }
    }
    let bar = lay.bar;
    for (t, r) in &lay.tools {
        assert!(r.y >= bar.y && r.bottom() <= bar.bottom(), "{what}: {t:?} inside the command bar");
    }
    for r in &lay.nav_rows {
        assert!(r.x >= lay.nav.x && r.right() <= lay.nav.right(), "{what}: nav rows inside the pane");
    }
}

fn board1(g: &crate::files_wire::Geo, size: (i32, i32)) -> Look {
    let mut v = fix::view();
    v.geo = Some(g.clone());
    v.size = size;
    v.look().expect("a look once the drawing numbers are known")
}

fn board2(g: &crate::files_wire::Geo, size: (i32, i32)) -> Look {
    let mut v = fix::in_bilder();
    v.geo = Some(g.clone());
    v.size = size;
    v.sel.only("Sonnenuntergang.jpg".as_ref());
    let p = PathBuf::from("/data/Bilder/Sonnenuntergang.jpg");
    let prog = |name: &str, default| bitsfiles::Program { id: name.into(), name: name.into(), argv: vec![name.into(), p.clone().into_os_string()], default };
    v.choices = Some((p.clone(), Ok(vec![prog("Bildbetrachter", true), prog("Brave", false), prog("LibreOffice Draw", false)])));
    // Ordner.dc.html's menu at (330, 292) of the content area, which begins at (265, 109).
    v.begin_address();
    v.open_menu(Kind::Item, (265.0 + 330.0, 109.0 + 292.0));
    v.menu_hover(0, 1);
    v.look().unwrap()
}

fn board3(g: &crate::files_wire::Geo, size: (i32, i32)) -> Look {
    let mut v = fix::view();
    v.geo = Some(g.clone());
    v.size = size;
    v.go(Place::Folder(PathBuf::from("/data")));
    let seq = v.seq;
    let folders = ["Bilder", "Dokumente", "Downloads", "Musik", "Spiele", "Videos", "Desktop"].map(|n| fix::entry("/data", n, true, 0));
    v.listed(seq, Ok(bitsfiles::Listing { dir: "/data".into(), entries: folders.to_vec(), hidden: 0, unreadable: Vec::new() }));
    v.set_mode(Mode::Icons);
    fix::asking(&mut v);
    v.look().unwrap()
}

/// At the draft's own size the parts have the draft's numbers: the command bar 52 high, the address row 56, the
/// navigation pane 264 wide with rows 32 high from 14 below its top, the search field 340 wide 12 from the
/// right, the status line 34, the folder tiles 96 high, the drive tiles 100.
#[test]
fn the_boards_numbers_at_the_drafts_size() {
    let g = fix::geo();
    let l = board1(&g, fix::board_size(&g));
    let lay = laid(&l);
    let near = |a: f32, b: f32| (a - b).abs() < 1.5;
    assert!(near(lay.w, 1600.0), "{}", lay.w);
    assert_eq!((lay.bar.h, lay.nav.w), (BAR_H, NAV_W));
    assert!(near(lay.nav.y, 108.0) && near(lay.nav_rows[0].y, 122.0) && near(lay.nav_rows[0].h, 32.0));
    assert!(near(lay.search.w, 340.0) && near(lay.search.right(), 1588.0) && near(lay.search.h, 38.0));
    assert!(near(lay.status.h, 34.0) && near(lay.status.bottom(), 856.0));
    let (tool_new, tool_cut) = (lay.tools[0].1, lay.tools[1].1);
    assert!(near(tool_new.x, 12.0) && near(tool_new.h, 36.0) && near(tool_cut.w, 42.0));
    for (_, r) in &lay.rounds {
        assert!(near(r.w, 40.0) && near(r.h, 36.0));
    }
    let crate::files_layout_body::Body::Pc { folders, drives, labels, .. } = &lay.body else { panic!("Dieser PC") };
    assert!(near(folders[0].h, 96.0) && near(folders[0].x, 265.0 + 32.0) && near(labels[0].y, 109.0 + 24.0));
    assert!(near(drives[0].h, 100.0) && drives.len() == 3);
    // Three drives in three columns of one row, 12 apart.
    assert!(near(drives[1].x - drives[0].right(), 12.0) && near(drives[2].y, drives[0].y));
    assert_eq!(lay.tools.iter().map(|(t, _)| *t).collect::<Vec<_>>(), Tool::ALL.to_vec());
    assert!(near(lay.tools.last().unwrap().1.right(), 1588.0), "Details at the right end");
}

/// Ordner.dc.html: the details list's columns 190, 170 and 110 wide, rows 36 high and 2 apart under the head;
/// the context menu 300 wide with entries 34 high, the submenu 280 wide 8 right of it at its entry's height.
#[test]
fn the_details_list_and_its_menus_have_the_drafts_numbers() {
    let g = fix::geo();
    let l = board2(&g, fix::board_size(&g));
    let lay = laid(&l);
    let crate::files_layout_body::Body::Items { head: Some((row, cols)), cells, .. } = &lay.body else { panic!("details") };
    assert_eq!((cols[1].w, cols[2].w, cols[3].w), (190.0, 170.0, 110.0));
    assert_eq!(row.h, 34.0);
    assert_eq!(cells[0].1.h, 36.0);
    assert_eq!(cells[1].1.y - cells[0].1.bottom(), 2.0);
    assert!(cells[0].1.y > row.bottom());
    let (m, s) = (&lay.floats.menus[0], &lay.floats.menus[1]);
    assert_eq!((m.r.w, s.r.w), (300.0, 280.0));
    assert_eq!(m.entries[0].h, crate::files_layout_float::ENTRY_H);
    assert_eq!(s.r.x - m.r.right(), 8.0);
    assert_eq!(s.r.y, m.entries[1].y - crate::files_layout_float::MENU_PAD);
    assert!(lay.crumbs.is_empty(), "the address line in edit mode has no crumbs");
}

/// Kopieren.dc.html: the copy window 720 wide in the middle, its three choices 68 high and 10 apart, the note
/// card 720 wide the board's 79 px under it, both at the board's places (the copy window's top 250 and the note's
/// 868 on the board are 102 and 720 in the window's content); the window under it waits (dimmed) and hits nothing.
#[test]
fn the_copy_window_has_the_drafts_numbers_and_takes_the_clicks() {
    let g = fix::geo();
    let l = board3(&g, fix::board_size(&g));
    let lay = laid(&l);
    let c = lay.floats.copy.as_ref().expect("the copy window");
    assert_eq!(c.r.w, 720.0);
    assert!((c.r.x + c.r.w / 2.0 - lay.w / 2.0).abs() < 1.0);
    assert_eq!(c.choices.len(), 3);
    assert!(c.choices.iter().all(|r| r.h == 68.0));
    assert_eq!(c.choices[1].y - c.choices[0].bottom(), 10.0);
    let (note, _) = lay.floats.note.as_ref().expect("the note of the names that meet");
    assert_eq!(note.w, 720.0);
    assert_eq!(c.r.h, 539.0, "the board's question is as high here as NOTE_GAP takes it");
    assert_eq!(note.y - c.r.bottom(), crate::files_layout_float::NOTE_GAP);
    assert!((c.r.y - 102.0).abs() < 0.5 && (note.y - 720.0).abs() < 0.5 && note.h == 64.0, "copy at {}, note at {} ({} high)", c.r.y, note.y, note.h);
    assert!(l.dim);
    let crate::files_layout_body::Body::Items { cells, .. } = &lay.body else { panic!("large icons") };
    let r = cells[0].1;
    assert_eq!(r.h, 150.0);
    assert_eq!(lay.hit(&l, r.x + 5.0, r.y + 5.0), Some(Hit::Panel), "the dimmed window takes no click");
    assert_eq!(lay.hit(&l, c.buttons[0].1.x + 2.0, c.buttons[0].1.y + 2.0), Some(Hit::Button(Btn::Cancel)));
}

/// All three boards keep the rules at the Mini-PC's output and at 1920x1080 at 100 %, at the draft's window
/// size and at a whole tile.
#[test]
fn every_control_of_the_three_boards_is_inside_its_row_and_hit() {
    let mini = fix::geo();
    let other = fix::geo_at(1.0);
    for (g, name) in [(&mini, "125 %"), (&other, "100 %")] {
        for size in [fix::board_size(g), fix::logical(g, 2300.0, 1260.0), fix::logical(g, 1100.0, 700.0)] {
            check(&board1(g, size), &format!("board 1 {name} {size:?}"));
            check(&board2(g, size), &format!("board 2 {name} {size:?}"));
            check(&board3(g, size), &format!("board 3 {name} {size:?}"));
        }
    }
}

/// The views' grids: six folder tiles across at the draft's width, seven large icons, the visible range follows
/// the scroll and the last row's bottom can be reached.
#[test]
fn grids_scroll_and_say_which_items_are_on_screen() {
    let main = main_rect(1600.0, 856.0, false);
    let icons = crate::files_layout_body::Grid::of(Mode::Icons, main);
    assert_eq!(icons.cols, 7);
    let tiles = crate::files_layout_body::Grid::of(Mode::Tiles, main);
    assert_eq!(tiles.cols, 6);
    let rows = crate::files_layout_body::Grid::of(Mode::Details, main);
    let (first, n) = rows.visible(10_000, 0.0);
    assert_eq!(first, 0);
    assert!(n < 30, "only what fits: {n}");
    let max = rows.max_scroll(10_000);
    let (first, n) = rows.visible(10_000, max);
    assert_eq!(first + n, 10_000, "the last item is on screen at the end");
    assert!(rows.cell(9_999, max).bottom() <= rows.view.bottom() + 0.01);
    assert_eq!(rows.reveal(5_000, 0.0, 10_000), rows.cell(5_000, 0.0).bottom() - rows.view.bottom());
    assert_eq!(rows.reveal(0, max, 10_000), 0.0);
}

/// Every text the view draws has a glyph in the fonts that draw it (fontdue falls back to nothing): the board's
/// signs ▴ ▾ › ⌖ „ “ · … and the German words.
#[test]
fn every_sign_the_view_draws_has_a_glyph() {
    let m = Metrics::new(&fix::geo());
    let ui = m.font(crate::text::Family::Ui, 14.0, crate::text::Weight::Regular);
    let mono = m.label(11.0);
    let display = m.font(crate::text::Family::Display, 22.0, crate::text::Weight::SemiBold);
    let g = fix::geo();
    let mut texts: Vec<String> = ["›", "…", "⌖", "·", "„Hafen.jpg“", "▴", "▾", "ÄÖÜäöüß", crate::files_text::FOR_ALL, "Größe", "Änderungsdatum"].map(String::from).to_vec();
    for l in [board1(&g, fix::board_size(&g)), board2(&g, fix::board_size(&g)), board3(&g, fix::board_size(&g))] {
        texts.extend(l.nav.iter().map(|r| r.text.clone()));
        texts.extend(l.menus.iter().flat_map(|m| m.entries.iter().flat_map(|e| e.text.clone().into_iter().chain([e.key.clone()]))));
        if let Some(c) = &l.copy {
            texts.extend([c.title.clone(), c.state.clone(), c.left.clone(), c.right.clone()]);
            texts.extend(c.from_to.iter().map(|(s, _)| s.clone()));
            if let Some(q) = &c.question {
                texts.extend(q.text.iter().map(|(s, _)| s.clone()));
                texts.extend(q.choices.iter().flat_map(|c| [c.title.clone(), c.sub.clone()]));
            }
        }
        texts.extend(l.note.clone());
        if let Content::Pc { notes, drives, .. } = &l.content {
            texts.extend(notes.clone());
            texts.extend(drives.iter().map(|d| d.caption.clone()));
        }
    }
    for t in &texts {
        for c in t.chars().filter(|c| !c.is_whitespace()) {
            for (f, name) in [(&ui, "ui"), (&mono, "mono"), (&display, "display")] {
                assert!(f.draws(c), "{name} draws {c:?} of {t:?}");
            }
        }
    }
}

/// A look's command bar names only the tools that act: nothing selected on Dieser PC leaves the five icon tools
/// off; a selected file in a folder turns Ausschneiden, Kopieren, Umbenennen and the Papierkorb on.
#[test]
fn the_command_bar_says_which_tools_act() {
    let g = fix::geo();
    let l = board1(&g, fix::board_size(&g));
    for t in [Tool::Cut, Tool::Copy, Tool::Paste, Tool::Rename, Tool::Delete] {
        assert!(!l.enabled.contains(&t), "{t:?}");
    }
    let l = board2(&g, fix::board_size(&g));
    for t in [Tool::Cut, Tool::Copy, Tool::Rename, Tool::Delete] {
        assert!(l.enabled.contains(&t), "{t:?}");
    }
    assert!(!l.enabled.contains(&Tool::Paste), "nothing on the clipboard");
    let crate::files_look::Content::Items(it) = &l.content else { panic!() };
    assert_eq!((it.sort, it.descending), (Col::Name, false));
}

//! FP-1: the layout keeps everything inside the window and lays out only the rows on screen, a new look keeps
//! the scroll, pictures come from bytes or the program's own folder only, `ctl prog` names what was drawn, and the
//! file view's line frames through the shared helper.

use std::collections::HashMap;
use std::io::Write;

use progwin::msg::encode;
use progwin::{ListRow, Look, Node, Role, Source, ToDesk};

use crate::layout::Rect;
use crate::pwin::image::{Job, decode, pixels, read_beneath};
use crate::pwin::lay::{Ins, M, lay};
use crate::pwin::tests::{PID, feed, new_app, opened};
use crate::theme::Theme;

fn s(t: &str) -> String {
    t.to_string()
}

fn rows(n: usize) -> Vec<ListRow> {
    (0..n).map(|i| ListRow { text: format!("Zeile {i}"), ..Default::default() }).collect()
}

fn laid(root: &Node, c: Rect, scroll: &HashMap<String, i32>) -> crate::pwin::lay::Laid {
    let t = Theme::default();
    let m = M::of(&t);
    let mut wraps = HashMap::new();
    lay(root, c, &m, &mut Ins { scroll, pics: &HashMap::new(), wraps: &mut wraps })
}

/// A list of 100 000 rows lays out only the rows on screen, at the top and scrolled to its end, and scrolls no
/// further than its last row.
#[test]
fn a_list_of_the_most_rows_lays_out_only_what_shows() {
    let root = Node::Column { id: s("page"), children: vec![Node::Heading { id: s("h"), text: s("Liste") }, Node::List { id: s("rows"), rows: rows(progwin::check::MAX_ROWS), selected: None }] };
    let c = Rect { x: 0, y: 0, w: 1200, h: 800 };
    let top = laid(&root, c, &HashMap::new());
    let m = M::of(&Theme::default());
    assert!(top.rows_laid > 0 && top.rows_laid <= (c.h / m.row_h + 2) as usize, "{} rows laid", top.rows_laid);
    let area = top.areas.iter().find(|a| a.id == "rows").expect("the list scrolls");
    let far = HashMap::from([(s("rows"), i32::MAX)]);
    let end = laid(&root, c, &far);
    let last = end.items.iter().filter_map(|i| if let crate::pwin::lay::Paint::Row { index, .. } = i.paint { Some(index) } else { None }).max();
    assert_eq!(last, Some(progwin::check::MAX_ROWS as u32 - 1), "scrolled to the end, the last row shows");
    assert!(end.rows_laid <= (c.h / m.row_h + 2) as usize);
    assert_eq!(area.max, progwin::check::MAX_ROWS as i32 * m.row_h - area.view.h);
}

/// A new look keeps where Georg scrolled: the same list shows the same rows after it.
#[test]
fn the_scroll_stays_when_a_new_look_comes() {
    let (_d, mut app) = new_app();
    let look = |n: usize| Look { root: Node::Column { id: s("page"), children: vec![Node::List { id: s("rows"), rows: rows(n), selected: None }] } };
    let (no, mut r, mut theirs) = opened(&mut app, &look(1000));
    let c = Rect { x: 10, y: 10, w: 900, h: 600 };
    app.pwin_lay(no, c).unwrap();
    app.pointer = (300.0, 300.0).into();
    app.page_scroll(PID, 20.0);
    let first = |app: &mut crate::state::App| app.pwin_lay(no, c).unwrap().items.iter().find_map(|i| if let crate::pwin::lay::Paint::Row { index, .. } = i.paint { Some(index) } else { None });
    let before = first(&mut app).unwrap();
    assert!(before > 0, "the wheel scrolled the list");
    theirs.write_all(&encode(&ToDesk::Look(look(1001)))).unwrap();
    assert!(feed(&mut app, no, &mut r).0);
    assert_eq!(first(&mut app), Some(before));
}

/// Whatever the program sends and however small the window, everything drawn and clickable lies inside the
/// window's content, and the image drawn is the content's size.
#[test]
fn every_part_stays_inside_the_window_whatever_the_sizes() {
    let long = "x".repeat(progwin::check::MAX_TEXT);
    let mut deep = Node::Text { id: s("deep"), text: long.clone(), role: Role::Warn };
    for i in 0..progwin::check::MAX_DEPTH - 2 {
        deep = if i % 2 == 0 { Node::Card { id: format!("c{i}"), role: Role::Plain, children: vec![deep] } } else { Node::Scroll { id: format!("s{i}"), children: vec![deep] } };
    }
    let buttons = (0..64).map(|i| Node::Button { id: format!("b{i}"), text: long.clone(), role: Role::Accent, enabled: true }).collect();
    let root = Node::Side {
        id: s("side"),
        items: (0..64).map(|i| format!("Seite {i}")).collect(),
        chosen: 70,
        children: vec![Node::Column { id: s("page"), children: vec![Node::Row { id: s("row"), children: buttons }, deep, Node::Tabs { id: s("t"), tabs: vec![long.clone(); 64], chosen: 0 }, progwin::sample::look("").root] }],
    };
    let t = Theme::default();
    let m = M::of(&t);
    for (w, h) in [(1, 1), (10, 10), (300, 200), (2560, 1440)] {
        let c = Rect { x: 40, y: 70, w, h };
        let scroll = HashMap::from([(s(""), 999_999), (s("notes"), -5)]);
        let l = laid(&root, c, &scroll);
        for it in &l.items {
            assert!(it.clip.clip(c) == Some(it.clip), "{w}x{h}: {} clip {:?} outside {c:?}", it.id, it.clip);
        }
        for (hit, b) in &l.hits {
            assert!(b.clip(c) == Some(*b), "{w}x{h}: {hit:?} at {b:?}");
        }
        let pics = HashMap::new();
        let canvas = crate::pwin::draw::draw(&crate::pwin::draw::Look { laid: &l, hover: None, edit: None, dialog: None, pics: &pics }, &t, &m);
        let p = crate::header::px_rect(c, t.scale);
        assert_eq!((canvas.w as i32, canvas.h as i32), (p.w, p.h));
    }
}

fn job(source: Source) -> Job {
    Job { link: 1, id: s("bild"), key: 0, source, window: s("progwin-demo") }
}

/// Pictures come as PNG or JPEG bytes, or as a plain file below the program's own data folder: not through a link,
/// not above the folder, not a folder, not over 4 MiB; anything but PNG and JPEG is refused.
#[test]
fn pictures_come_from_bytes_or_the_programs_folder_only() {
    let px = pixels(progwin::sample::PIXEL_PNG).unwrap();
    assert_eq!((px.w, px.h), (1, 1));
    assert!(pixels(b"GIF89a").is_err_and(|e| e.contains("weder PNG noch JPEG")));
    let jpeg = crate::files_thumbs::tests::jpeg();
    let j = pixels(&jpeg).unwrap();
    assert!(j.w > 0 && j.h > 0);
    let root = crate::library::tests::scratch("pwin-pics");
    let mine = root.join("progwin-demo");
    std::fs::create_dir_all(mine.join("bilder")).unwrap();
    std::fs::write(mine.join("bilder/a.png"), progwin::sample::PIXEL_PNG).unwrap();
    std::fs::write(root.join("fremd.png"), progwin::sample::PIXEL_PNG).unwrap();
    std::os::unix::fs::symlink(root.join("fremd.png"), mine.join("link.png")).unwrap();
    std::fs::write(mine.join("gross.png"), vec![0u8; progwin::check::MAX_IMAGE + 1]).unwrap();
    assert!(decode(&job(Source::File(s("bilder/a.png"))), &root).is_ok());
    for (rel, why) in [("../fremd.png", ".."), ("link.png", "link.png"), ("bilder", "no plain file"), ("gross.png", "larger than 4 MiB"), ("fehlt.png", "fehlt.png")] {
        let r = read_beneath(&mine, rel);
        assert!(r.as_ref().is_err_and(|e| e.contains(why)), "{rel}: {:?}", r.map(|b| b.len()));
    }
    assert!(decode(&job(Source::bytes(b"kein Bild")), &root).is_err());
    assert!(decode(&job(Source::bytes(progwin::sample::PIXEL_PNG)), &root).is_ok());
}

/// The picture thread with its way back to the loop (`pwin_images_start`, as main starts it).
pub(crate) fn pictures(app: &mut crate::state::App) -> smithay::reexports::calloop::EventLoop<'static, crate::state::App> {
    let ev = smithay::reexports::calloop::EventLoop::try_new().unwrap();
    app.pwin_images_start(&ev.handle());
    ev
}

/// Turns the loop until line `no`'s pictures are decoded or failed (a guard of 20 s, not a wait).
pub(crate) fn until_pictures(app: &mut crate::state::App, ev: &mut smithay::reexports::calloop::EventLoop<'static, crate::state::App>, no: u64) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let waiting = |app: &crate::state::App| app.pwin.links.iter().find(|l| l.no == no).is_some_and(|l| l.win.pics.values().any(|p| matches!(p, crate::pwin::image::Pic::Waiting(_))));
    while waiting(app) {
        assert!(std::time::Instant::now() < end, "the pictures were not decoded within 20 s");
        ev.dispatch(Some(std::time::Duration::from_millis(50)), app).unwrap();
    }
}

/// `ctl prog` names the line and every part drawn with its words; `ctl hot` names what can be clicked, and while
/// the program's question shows, its two buttons.
#[test]
fn ctl_prog_names_every_part_drawn() {
    let (_d, mut app) = new_app();
    let mut ev = pictures(&mut app);
    let (no, _r, _t) = opened(&mut app, &progwin::sample::look("Noch nichts."));
    until_pictures(&mut app, &mut ev, no);
    let c = Rect { x: 0, y: 0, w: 1600, h: 4000 };
    app.pwin_lay(no, c).unwrap();
    let hot = app.pwin_hot(PID, c, None);
    for want in [format!("page pid={PID} press=add at="), "row=notes=3 at=".into(), "field=note at=".into(), "toggle=pinned at=".into()] {
        assert!(hot.contains(&want), "{want}: {hot}");
    }
    let d = app.pages.by_pid[&PID].confirm.clone().expect("the sample's question shows");
    let asked = app.pwin_hot(PID, c, Some(&d));
    assert!(asked.contains(&format!("page pid={PID} ok at=")) && asked.contains(&format!("page pid={PID} cancel at=")) && !asked.contains("press="), "{asked}");
    let out = crate::pwin::ctl::ctl(&mut app, &["prog"]).unwrap().unwrap();
    assert!(out.starts_with(&format!("prog line={no} exe=/bin/progwin-demo pid=99 window=progwin-demo page={PID} look=true")), "{out}");
    for want in ["item id=add kind=button role=accent text=\"Hinzufügen\" enabled=true", "kind=heading text=\"Notizen\"", "item id=pixel kind=image alt=\"Ein grüner Punkt\" pic=1x1", "item id=echo kind=text role=muted text=\"Noch nichts.\""] {
        assert!(out.contains(want), "{want}: {out}");
    }
    assert!(out.ends_with("end"));
    assert!(crate::pwin::ctl::ctl(&mut app, &["prog", "andere"]).unwrap().unwrap() == "end");
    let report = app.page_report();
    assert!(report.contains("address=programm/progwin-demo") && report.contains("window=progwin-demo"), "{report}");
}

/// The file view's line cuts its frames with progwin's helper: one frame reader for both lines.
#[test]
fn the_file_views_line_frames_through_the_shared_helper() {
    let src = include_str!("../files_wire.rs");
    assert!(src.contains("progwin::frame::Frames") && src.contains("progwin::frame::open()"));
    assert!(!src.contains("const MAX_FRAME") && !src.contains("fn next_body"), "no reader of its own");
}

/// A program window is the library entry's window (its app id, its address), opens for its line only and is not
/// started again by a restored session.
#[test]
fn a_program_window_is_its_programs_and_opens_for_its_line_only() {
    let (_d, mut app) = new_app();
    app.page_spawned(PID, &crate::pwin::tests::page_argv());
    let st = &app.pages.by_pid[&PID];
    assert_eq!((st.kind, st.address.as_str()), (crate::page_kind::PageKind::Program, "programm/progwin-demo"));
    assert_eq!(st.prog.as_ref().map(|o| o.app_id.as_str()), Some("progwin-demo"));
    let argv: Vec<String> = crate::pwin::tests::page_argv().iter().map(|a| a.to_string()).collect();
    assert!(!crate::room::restartable(&argv));
    app.open_page("program", crate::address::Where::Tab, None);
    assert!(app.pending_open.is_empty(), "no address opens one");
    assert_eq!(app.desk.notice.as_ref().map(|n| n.text.as_str()), Some("Ein Programmfenster öffnet nur sein Programm."));
}

//! Wave 60: the file view stays a process apart from the compositor: bitscomp takes the link only from a file
//! view it started (SO_PEERCRED), tells it the drawing numbers, keeps the look it sends and drops a link that
//! breaks or sends what is no message; the compositor's own files never use the engine; a file view's page
//! starts with its path in the argv (its case kept) and is a page of its own kind.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use smithay::reexports::calloop::EventLoop;
use smithay::reexports::wayland_server::Display;

use super::*;
use crate::files_test_fix as fix;
use crate::files_wire::{Dec, Wire};
use crate::page_app::PageState;

fn new_app() -> (Display<App>, App) {
    let d = Display::<App>::new().expect("display");
    let app = App::new(d.handle(), "wl-files-test".into(), (2560, 1440));
    (d, app)
}

fn me() -> u32 {
    std::process::id()
}

/// The next whole message the view gets (blocking up to a second).
fn read_to_view(s: &mut UnixStream) -> ToView {
    s.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    let mut len = [0u8; 4];
    s.read_exact(&mut len).expect("a frame");
    let mut body = vec![0u8; u32::from_le_bytes(len) as usize];
    s.read_exact(&mut body).unwrap();
    ToView::get(&mut Dec::new(&body)).unwrap()
}

/// A peer that is no file view bitscomp started gets no link; a file view gets one, the theme's drawing numbers
/// first, and a second link of the same process is refused.
#[test]
fn only_a_file_view_bitscomp_started_is_linked() {
    let (_d, mut app) = new_app();
    let ev: EventLoop<App> = EventLoop::try_new().unwrap();
    let (ours, _theirs) = UnixStream::pair().unwrap();
    app.files_accept(&ev.handle(), ours);
    assert!(app.files.conns.is_empty(), "this pid is no file view");
    app.pages.by_pid.insert(me(), PageState::new("einstellungen"));
    let (ours, _theirs) = UnixStream::pair().unwrap();
    app.files_accept(&ev.handle(), ours);
    assert!(app.files.conns.is_empty(), "a settings page is no file view");
    app.pages.by_pid.insert(me(), PageState::new(crate::page_kind::FILES));
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    app.files_accept(&ev.handle(), ours);
    assert!(app.files.conns.contains_key(&me()));
    assert_eq!(read_to_view(&mut theirs), ToView::Geo(geo_of(&app.theme)));
    assert_eq!(read_to_view(&mut theirs), ToView::Programs(crate::files_page::programs_of(&app.library)), "then the library's programs (Georg 27.11.)");
    app.library = std::sync::Arc::new(crate::library::Index::builtin());
    app.files_look(me());
    assert!(matches!(read_to_view(&mut theirs), ToView::Programs(_)), "again once the library's index was swapped");
    let (again, _t) = UnixStream::pair().unwrap();
    app.files_accept(&ev.handle(), again);
    assert_eq!(app.files.conns.len(), 1);
}

/// The look a file view sends is kept for drawing (a frame follows); bytes that are no message drop the link, and
/// so does the process's end.
#[test]
fn the_look_is_kept_and_a_broken_link_dropped() {
    let (_d, mut app) = new_app();
    let mut ev: EventLoop<App> = EventLoop::try_new().unwrap();
    app.pages.by_pid.insert(me(), PageState::new(crate::page_kind::FILES));
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    app.files_accept(&ev.handle(), ours);
    let look = fix::in_bilder().look().unwrap();
    theirs.write_all(&frame(&ToDesk::Look(Box::new(look.clone())))).unwrap();
    app.needs_frame = false;
    ev.dispatch(Some(Duration::from_millis(200)), &mut app).unwrap();
    assert_eq!(app.files.conns[&me()].look.as_deref(), Some(&look));
    assert!(app.needs_frame);
    assert_eq!(app.files_look(me()).as_deref(), Some(&look));
    assert_eq!(app.files_place(me()).as_deref(), Some("D:\\Bilder"), "the address bar shows the open folder (Georg 27.11.)");
    let mut at_pc = look.clone();
    at_pc.place = fix::view().look().unwrap().place;
    assert_eq!(at_pc.place, None, "Dieser PC keeps the page's address");
    theirs.write_all(&[3, 0, 0, 0, 9, 9, 9]).unwrap();
    ev.dispatch(Some(Duration::from_millis(200)), &mut app).unwrap();
    assert!(app.files.conns.is_empty(), "no such message: the link goes");
    let (ours, theirs) = UnixStream::pair().unwrap();
    app.files_accept(&ev.handle(), ours);
    drop(theirs);
    ev.dispatch(Some(Duration::from_millis(200)), &mut app).unwrap();
    assert!(app.files.conns.is_empty(), "the process ended");
}

/// A file view bitscomp starts is a page of its own kind: `bitscomp page dateien START`, the address `dateien`
/// for every start, the start (a drive path's case too) only in the argv, so a restored session finds it again.
#[test]
fn a_file_views_page_and_its_argv() {
    let a = argv(crate::room::RoomKind::Windows, Some("D:\\Bilder\\Hafen.JPG"));
    assert_eq!(&a[1..], ["page", "dateien", "D:\\Bilder\\Hafen.JPG"]);
    // bitseject serves only this process (its peer check reads the argv): the two words are the ones it expects.
    let words: Vec<&[u8]> = a[1..3].iter().map(|w| w.as_bytes()).collect();
    assert_eq!(words, bitseject::peer::FILE_VIEW_ARGS, "bitseject's file view argv");
    assert_eq!(bitseject::peer::FILE_VIEW_EXE, "/boot/BITSOS2/bin/bitscomp");
    assert_eq!(argv(crate::room::RoomKind::Windows, None)[3], crate::files_proc::PC_WORD);
    // As started from the installed bitscomp (the test program has another name).
    let installed: Vec<String> = std::iter::once("/boot/BITSOS2/bin/bitscomp".to_string()).chain(a[1..].iter().cloned()).collect();
    let refs: Vec<&str> = installed.iter().map(String::as_str).collect();
    assert_eq!(crate::page_app::is_page_argv(&refs).as_deref(), Some("dateien"));
    assert!(crate::room::restartable(&a), "a restored session starts it again");
    let (_d, mut app) = new_app();
    app.page_spawned(4242, &refs);
    let s = &app.pages.by_pid[&4242];
    assert_eq!((s.kind, s.address.as_str()), (PageKind::Files, "dateien"));
    assert!(app.files.conns.is_empty(), "bitscomp waits for the process; it reads and starts nothing itself");
    assert_eq!(PageKind::Files.app_id(), crate::page_kind::FILES_ID);
    assert_eq!(PageKind::of_app_id(crate::page_kind::FILES_ID), Some(PageKind::Files));
    assert_eq!(PageKind::Files.title(), "Datei-Explorer");
    for a in ["dateien", "Dateien", "datei-explorer"] {
        assert_eq!(PageKind::of_address(a), PageKind::Files, "{a}");
    }
}

/// The compositor's side of the file view never names the engine: listing, watching and the jobs live in the
/// file view's process only (files_proc, files_engine, the model), so no disk access can stop the desktop.
#[test]
fn the_compositors_side_never_uses_the_engine() {
    for (name, src) in [
        ("files_page.rs", include_str!("files_page.rs")),
        ("files_render.rs", include_str!("files_render.rs")),
        ("files_draw.rs", include_str!("files_draw.rs")),
        ("files_draw_float.rs", include_str!("files_draw_float.rs")),
        ("files_draw_items.rs", include_str!("files_draw_items.rs")),
        ("files_layout.rs", include_str!("files_layout.rs")),
        ("files_layout_body.rs", include_str!("files_layout_body.rs")),
        ("files_layout_float.rs", include_str!("files_layout_float.rs")),
        ("files_look.rs", include_str!("files_look.rs")),
        ("files_wire.rs", include_str!("files_wire.rs")),
        ("files_icons.rs", include_str!("files_icons.rs")),
    ] {
        assert!(!src.contains("bitsfiles"), "{name} names the engine");
    }
}

/// The wire carries a whole look there and back unchanged, and cuts frames that arrive in pieces.
#[test]
fn a_look_crosses_the_wire_whole() {
    let mut v = fix::view();
    fix::asking(&mut v);
    for look in [fix::in_bilder().look().unwrap(), v.look().unwrap()] {
        let bytes = frame(&ToDesk::Look(Box::new(look.clone())));
        let mut f = Frames::default();
        let (a, b) = bytes.split_at(bytes.len() / 2);
        f.fill(&mut std::io::Cursor::new(a.to_vec())).unwrap();
        assert!(f.next::<ToDesk>().is_none(), "half a frame waits");
        f.fill(&mut std::io::Cursor::new(b.to_vec())).unwrap();
        assert_eq!(f.next::<ToDesk>(), Some(Ok(ToDesk::Look(Box::new(look)))));
    }
    let mut f = Frames::default();
    f.fill(&mut std::io::Cursor::new(frame(&ToView::Go("D:\\Bilder".into())))).unwrap();
    assert_eq!(f.next::<ToView>(), Some(Ok(ToView::Go("D:\\Bilder".into()))), "the address bar's place for the view shown");
    let mut f = Frames::default();
    f.fill(&mut std::io::Cursor::new(vec![255, 255, 255, 255, 0])).unwrap();
    assert!(matches!(f.next::<ToDesk>(), Some(Err(_))), "a frame too big is refused");
}

/// The content drawn from a look: the image has the content's size, the Neu button is accent, the selected row
/// accent-soft (Ordner.dc.html).
#[test]
fn the_content_is_drawn_in_the_drafts_colours() {
    let t = crate::theme::test_theme();
    let mut v = fix::in_bilder();
    v.sel.only("Sonnenuntergang.jpg".as_ref());
    let look = v.look().unwrap();
    let m = crate::files_layout::Metrics::new(&look.geo);
    let lay = crate::files_layout::layout(&look, &m);
    let px = crate::header::px_rect(crate::layout::Rect { x: 0, y: 0, w: look.size.0, h: look.size.1 }, t.scale);
    let c = crate::files_draw::draw(&look, &lay, t, &m, &Default::default(), (px.w, px.h));
    assert_eq!((c.w, c.h), (px.w, px.h));
    let k = look.geo.board as f32;
    let at = |r: crate::files_layout::R, dx: f32| c.pixel(((r.x + dx) * k) as i32, ((r.y + r.h / 2.0) * k) as i32);
    assert_eq!(at(lay.tools[0].1, 4.0), crate::canvas::pack(t.accent), "Neu");
    let crate::files_layout_body::Body::Items { cells, .. } = &lay.body else { panic!() };
    assert_eq!(at(cells[6].1, cells[6].1.w - 4.0), crate::canvas::pack(t.accent_soft), "the selected row");
    assert_eq!(at(cells[5].1, cells[5].1.w - 4.0), crate::canvas::pack(t.bg), "a row not selected");
}

/// Wave 63: the icons of "Anderes Programm wählen …"'s rows come from bitscomp's own index by each row's id (the
/// view process sends no pixels); a program the index does not know shows its letter
#[test]
fn the_pick_dialogs_icons_come_from_the_library_by_id() {
    let (_d, mut app) = new_app();
    let mut ix = crate::library::Index::builtin();
    let mut e = ix.entries[0].clone();
    e.id = "gimp".into();
    e.name = "GIMP".into();
    let img = std::sync::Arc::new(crate::icon_png::Argb { w: 1, h: 1, px: vec![0xff00_ff00] });
    e.icon = crate::library::Icon::Image("/apps/gimp/gimp.png".into(), img);
    ix.entries.push(e.clone());
    app.library = std::sync::Arc::new(ix);
    let row = |id: &str, name: &str| crate::files_look::PickRow { id: id.into(), name: name.into(), sub: String::new() };
    let look = crate::files_look::PickLook {
        title: String::new(),
        line: String::new(),
        search: Default::default(),
        placeholder: String::new(),
        fit: 2,
        first: 0,
        total: 2,
        rows: vec![row("gimp", "GIMP"), row("weg", "Weg")],
        hl: None,
        empty: String::new(),
        buttons: Vec::new(),
    };
    assert_eq!(app.pick_icons(Some(&look)), [e.icon, crate::library::Icon::Fallback('W')]);
    assert!(app.pick_icons(None).is_empty());
}

/// Wave 63: bitscomp keeps a thumbnail's pixels while the latest look names it and drops them with a look that
/// does not; the draw puts them into the item's icon square
#[test]
fn thumbnails_are_kept_while_the_look_names_them() {
    let (_d, mut app) = new_app();
    let mut ev: EventLoop<App> = EventLoop::try_new().unwrap();
    app.pages.by_pid.insert(me(), PageState::new(crate::page_kind::FILES));
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    app.files_accept(&ev.handle(), ours);
    let red = crate::icon_png::Argb { w: 4, h: 4, px: vec![0xffff_0000; 16] };
    let mut v = fix::in_bilder();
    v.set_mode(crate::files_look::Mode::Icons);
    let mut look = v.look().unwrap();
    let crate::files_look::Content::Items(it) = &mut look.content else { panic!() };
    let n = it.items.iter().position(|i| i.name == "Sonnenuntergang.jpg").unwrap();
    it.items[n].thumb = Some(7);
    theirs.write_all(&frame(&ToDesk::Thumb(7, red.clone()))).unwrap();
    theirs.write_all(&frame(&ToDesk::Look(Box::new(look.clone())))).unwrap();
    ev.dispatch(Some(Duration::from_millis(200)), &mut app).unwrap();
    assert_eq!(app.files_pics(me()).get(&7).map(|p| (**p).clone()), Some(red));
    let t = crate::theme::test_theme();
    let m = crate::files_layout::Metrics::new(&look.geo);
    let lay = crate::files_layout::layout(&look, &m);
    let px = crate::header::px_rect(crate::layout::Rect { x: 0, y: 0, w: look.size.0, h: look.size.1 }, t.scale);
    let c = crate::files_draw::draw(&look, &lay, t, &m, &app.files_pics(me()), (px.w, px.h));
    let crate::files_layout_body::Body::Items { cells, .. } = &lay.body else { panic!() };
    let r = cells.iter().find(|(i, _)| *i == it_first(&look) + n).unwrap().1;
    let k = look.geo.board as f32;
    let top = r.y + (r.h - 72.0 - 10.0 - 20.0) / 2.0;
    assert_eq!(c.pixel(((r.x + r.w / 2.0) * k) as i32, ((top + 36.0) * k) as i32), crate::canvas::pack([1.0, 0.0, 0.0, 1.0]), "the thumbnail in the icon's square");
    look.content = fix::in_bilder().look().unwrap().content;
    theirs.write_all(&frame(&ToDesk::Look(Box::new(look)))).unwrap();
    ev.dispatch(Some(Duration::from_millis(200)), &mut app).unwrap();
    assert!(app.files_pics(me()).is_empty(), "a look without it: dropped");
    // A thumbnail whose size and pixels disagree is no message.
    let mut bad = frame(&ToDesk::Thumb(8, crate::icon_png::Argb { w: 1, h: 1, px: vec![1] }));
    bad[4 + 1 + 8..4 + 1 + 8 + 4].copy_from_slice(&2u32.to_le_bytes());
    let mut f = Frames::default();
    f.fill(&mut std::io::Cursor::new(bad)).unwrap();
    assert!(matches!(f.next::<ToDesk>(), Some(Err(_))));
}

fn it_first(look: &crate::files_look::Look) -> usize {
    match &look.content {
        crate::files_look::Content::Items(it) => it.first,
        _ => 0,
    }
}

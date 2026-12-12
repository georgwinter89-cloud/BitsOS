//! Wave 53: the room kinds (names, keys, Windows files) and where a start's window goes after a workspace closed.

use smithay::input::keyboard::Keysym;

use super::*;
use crate::room_place::shifted;

#[test]
fn kinds_have_words_and_names() {
    for k in [RoomKind::BitsOs, RoomKind::Windows] {
        assert_eq!(RoomKind::of_word(k.word()), Some(k));
    }
    assert_eq!(RoomKind::of_word("Windows"), None, "the word is exact");
    assert_eq!(RoomKind::default(), RoomKind::BitsOs);
    assert_eq!((RoomKind::BitsOs.name(3), RoomKind::Windows.name(4)), ("Arbeitsraum 3".to_string(), "Windows-Raum 4".to_string()));
}

#[test]
fn alt_f4_is_a_windows_rooms_close_and_nothing_else_is_a_kinds_key() {
    assert_eq!(key(RoomKind::Windows, true, false, false, Keysym::F4), Some(Action::Close));
    assert_eq!(key(RoomKind::BitsOs, true, false, false, Keysym::F4), None, "a BitsOS room leaves Alt+F4 to the program");
    for (ctrl, logo) in [(true, false), (false, true)] {
        assert_eq!(key(RoomKind::Windows, true, ctrl, logo, Keysym::F4), None, "Ctrl+Alt+F4 and Super+Alt+F4 are not Alt+F4");
    }
    assert_eq!(key(RoomKind::Windows, false, false, false, Keysym::F4), None, "F4 alone is the program's");
    for kind in [RoomKind::BitsOs, RoomKind::Windows] {
        for sym in [Keysym::Return, Keysym::KP_Enter, Keysym::Tab] {
            assert_eq!(key(kind, true, false, false, sym), None, "{kind:?} {sym:?}");
        }
    }
}

#[test]
fn exe_and_msi_files_are_windows_files_and_start_through_bitsrun() {
    for p in ["/data/setup.exe", "/data/Downloads/Setup.EXE", " /data/x.msi ", "/run/media/e/Tool.Msi"] {
        assert!(windows_file(p), "{p}");
    }
    for p in ["setup.exe", "D:\\setup.exe", "/data/setup.exe/", "/data/readme.txt", "/data/exe", "programm/wine.exe"] {
        assert!(!windows_file(p), "{p}");
    }
    assert_eq!(windows_argv(" /data/Setup.exe "), ["/bin/bitsrun", "--windows", "/data/Setup.exe"]);
}

#[test]
fn a_starts_workspace_follows_the_removal_of_another() {
    // Workspaces 0..4, 2 goes, its windows into 1: a start of 3 is now 2, of 2 is 1, of 0 and 1 stays.
    assert_eq!([0, 1, 2, 3].map(|r| shifted(r, 2, 1)), [0, 1, 1, 2]);
    // 0 goes into 1 (its right neighbour): that one is now 0.
    assert_eq!([0, 1, 2].map(|r| shifted(r, 0, 1)), [0, 0, 1]);
}

fn new_app() -> (smithay::reexports::wayland_server::Display<App>, App) {
    let d = smithay::reexports::wayland_server::Display::<App>::new().expect("display");
    let app = App::new(d.handle(), "wl-room-test".into(), (2560, 1440));
    (d, app)
}

#[test]
fn the_menus_windows_room_is_a_new_shown_windows_room_with_its_own_number() {
    let (_d, mut app) = new_app();
    app.act(Action::NewWindowsRoom);
    app.act(Action::NewWorkspace);
    assert_eq!(app.desk.names, ["Arbeitsraum 1", "Windows-Raum 2", "Arbeitsraum 3"]);
    assert_eq!(app.desk.kinds, [RoomKind::BitsOs, RoomKind::Windows, RoomKind::BitsOs]);
    app.ws_switch(1);
    assert_eq!(app.room(), RoomKind::Windows);
    // An empty room goes with its kind: the lists stay together.
    assert!(app.ws_remove(0));
    assert_eq!((app.desk.kinds.as_slice(), app.desk.active), ([RoomKind::Windows, RoomKind::BitsOs].as_slice(), 0));
    assert!(app.ws_close_moving(0));
    assert_eq!((app.desk.names.as_slice(), app.desk.kinds.as_slice()), (["Arbeitsraum 3".to_string()].as_slice(), [RoomKind::BitsOs].as_slice()));
}

#[test]
fn ctl_makes_and_lists_windows_rooms() {
    let (_d, mut app) = new_app();
    let ctl = |app: &mut App, line: &str| {
        let words: Vec<&str> = line.split_whitespace().collect();
        crate::ctl_desk::execute(app, &words, line).expect("a desk command")
    };
    assert_eq!(ctl(&mut app, "ws new windows"), Ok("ws 2".into()));
    assert!(ctl(&mut app, "ws new dos").is_err());
    let list = ctl(&mut app, "ws").unwrap();
    assert!(list.contains("ws 1 active=false tiles=0 tabs=0 kind=bitsos name=\"Arbeitsraum 1\""), "{list}");
    assert!(list.contains("ws 2 active=true tiles=0 tabs=0 kind=windows name=\"Windows-Raum 2\""), "{list}");
}

#[test]
fn a_restart_brings_the_windows_room_back() {
    let (_d, mut app) = new_app();
    app.ws_new_kind(RoomKind::Windows);
    app.ws_new();
    let mut saved = app.session_now();
    // Only a session with programs is offered; this one is no program in PATH, so nothing starts.
    saved.spaces[1].tiles.push(vec![vec!["/nonexistent/wl-room-test-program".into()]]);
    let kinds: Vec<RoomKind> = saved.spaces.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [RoomKind::BitsOs, RoomKind::Windows, RoomKind::BitsOs]);
    let (back, _) = crate::session::decode(&crate::session::encode(&saved, &[])).unwrap();
    let (_d2, mut next) = new_app();
    next.session.loaded(back);
    next.session_restore();
    assert_eq!(next.desk.names, ["Arbeitsraum 1", "Windows-Raum 2", "Arbeitsraum 3"]);
    assert_eq!(next.desk.kinds, kinds, "the kinds came back with the names");
    assert_eq!(next.room(), RoomKind::BitsOs, "the shown one was Arbeitsraum 3");
}

#[test]
fn a_windows_rooms_entry_and_chip_carry_the_mark_in_the_accent() {
    let accent = |t: &crate::theme::Theme| crate::canvas::pack(t.accent);
    let count = |c: &crate::canvas::Canvas, r: crate::layout::Rect, want: u32| {
        (r.y..r.y + r.h).flat_map(|y| (r.x..r.x + r.w).map(move |x| (x, y))).filter(|&(x, y)| c.pixel(x, y) == want).count()
    };
    for kind in [RoomKind::BitsOs, RoomKind::Windows] {
        let (_d, mut app) = new_app();
        app.ws_new_kind(kind);
        app.ws_switch(0);
        // The Bühne (the default preset): the mark in the dot's place of the second chip.
        let t = app.theme.clone();
        let g = app.buehne().expect("the Bühne is the default");
        let look = crate::chrome_draw::buehne::HeaderLook {
            geo: g.clone(),
            theme: 0,
            chips: app.desk.names.iter().map(|n| (n.clone(), 0)).collect(),
            kinds: app.desk.kinds.clone(),
            active: 0,
            slug: "raum".into(),
            edit: None,
            blocks: vec![],
            clock: "12:00".into(),
            hover: None,
            notices: 0,
            library: false,
            closable: vec![true, true],
            tv: None,
        };
        let c = crate::chrome_draw::buehne::header(&look, &t);
        let p = crate::chrome_draw::Px::new(g.header, t.scale);
        let chip = p.r(g.chips[1]);
        let dot = crate::layout::Rect { x: chip.x + (10.0 * t.board) as i32, w: (16.0 * t.board) as i32, ..chip };
        let n = count(&c, dot, accent(&t));
        assert_eq!(n > 10, kind == RoomKind::Windows, "Bühne {kind:?}: {n} accent pixels in the dot's place");
        // The classic list: the mark before the name.
        app.settings.set("theme.layout.preset", "classic");
        app.apply_settings("theme.layout.preset");
        let (t, ch) = (app.theme.clone(), app.chrome());
        assert!(ch.list_shown, "the classic list is docked");
        let look = crate::chrome_draw::ListLook {
            chrome: ch.clone(),
            theme: 0,
            entries: app.desk.names.iter().map(|n| (n.clone(), "leer".to_string())).collect(),
            kinds: app.desk.kinds.clone(),
            minimized: vec![],
            active: 0,
            hover: None,
            closable: vec![true, true],
            more_open: false,
            home_lit: true,
        };
        let c = crate::chrome_draw::list(&look, &t);
        let p = crate::chrome_draw::Px::new(ch.list, t.scale);
        let e = ch.ws_items[1];
        let n = count(&c, p.r(crate::layout::Rect { x: e.x + 12, w: 20, ..e }), accent(&t));
        assert_eq!(n > 10, kind == RoomKind::Windows, "list {kind:?}: {n} accent pixels before the name");
    }
}

/// A start's window goes to the room it was started from; a Linux program starts in a Windows room as anywhere
/// (answer 5), and when its empty room is closed before the window comes, the window goes to the room then shown.
#[test]
fn a_start_remembers_its_room_and_follows_when_that_room_goes() {
    let (_d, mut app) = new_app();
    app.ws_new_kind(RoomKind::Windows);
    let pid = app.open_program(vec!["/bin/true".into()], crate::address::Where::Tile, None).expect("a Linux program starts in a Windows room");
    let room = |app: &App| app.pending_open.iter().find(|p| p.pid == pid).map(|p| p.room);
    assert_eq!(room(&app), Some(1), "started from Windows-Raum 2");
    app.ws_new();
    app.ws_switch(0);
    assert_eq!(room(&app), Some(1), "showing another room changes nothing");
    assert!(app.ws_remove(1), "the empty Windows room closes");
    assert_eq!((app.desk.names.as_slice(), room(&app)), (["Arbeitsraum 1".to_string(), "Arbeitsraum 3".to_string()].as_slice(), Some(0)), "its start now opens in the shown room");
}

/// Wave 60 and 61: Win+E alone opens the file view (in either room: each in its look, files_bits_room_tests);
/// drive paths and Linux paths that are no Windows program are places for it; a Windows program's path stays
/// Wine's. Wave 61 changed the rule on purpose: a BitsOS room has its own look now (step 55).
#[test]
fn win_e_and_the_places_of_the_file_view() {
    assert!(opens_files(false, false, true, false, Keysym::e));
    assert!(opens_files(false, false, true, false, Keysym::E));
    for (alt, ctrl, shift) in [(true, false, false), (false, true, false), (false, false, true)] {
        assert!(!opens_files(alt, ctrl, true, shift, Keysym::e));
    }
    assert!(!opens_files(false, false, false, false, Keysym::e), "E alone is the program's");
    for p in ["D:", "d:\\", "D:\\Bilder", " E:\\Fotos\\Hafen.JPG "] {
        assert!(drive_path(p), "{p}");
    }
    for p in ["D:Bilder", "\\\\server\\x", "/data", "Bilder", "1:\\"] {
        assert!(!drive_path(p), "{p}");
    }
    assert!(files_place("/data/Bilder"));
    assert!(!files_place("/data/setup.exe"));
    assert!(!files_place("bilder"));
}

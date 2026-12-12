//! Wave 53: the keys of a room's kind, driven as the keyboard sends them (evdev codes through smithay's xkb state):
//! Alt+F4 is bitscomp's in a Windows room and the program's in a BitsOS room; Alt+Enter is the program's in both;
//! Ctrl+Alt+Return stays the terminal's; Alt+Tab's strip shows only in a Windows room and ends when Alt is let go.

use smithay::input::keyboard::Keycode;
use smithay::reexports::wayland_server::Display;

use crate::input::InputEvent;
use crate::input::Origin::Physical;
use crate::room::RoomKind;
use crate::state::App;

const KEY_LEFTALT: u32 = 56;
const KEY_LEFTCTRL: u32 = 29;
const KEY_F4: u32 = 62;
const KEY_ENTER: u32 = 28;
const KEY_KPENTER: u32 = 96;
const KEY_TAB: u32 = 15;

fn new_app() -> (Display<App>, App) {
    let d = Display::<App>::new().expect("display");
    let mut app = App::new(d.handle(), "wl-room-keys-test".into(), (2560, 1440));
    // Ctrl+Alt+Return's terminal must not start on the host: no program is found in this PATH.
    app.spawn_env.push(("PATH".into(), "/nonexistent-room-keys-test".into()));
    (d, app)
}

fn key(app: &mut App, code: u32, pressed: bool) {
    app.handle_input_as(InputEvent::Key { code, pressed }, Physical);
}

/// Presses `mods` then `code`; returns (taken by bitscomp, forwarded presses added) at `code`'s press.
fn combo(app: &mut App, mods: &[u32], code: u32) -> (bool, u64) {
    for m in mods {
        key(app, *m, true);
    }
    let before = app.stats.keys_forwarded;
    key(app, code, true);
    let taken = app.intercepted.contains(&Keycode::new(code + 8));
    let forwarded = app.stats.keys_forwarded - before;
    key(app, code, false);
    for m in mods.iter().rev() {
        key(app, *m, false);
    }
    (taken, forwarded)
}

#[test]
fn alt_f4_is_bitscomps_only_in_a_windows_room() {
    let (_d, mut app) = new_app();
    assert_eq!(app.room(), RoomKind::BitsOs);
    assert_eq!(combo(&mut app, &[KEY_LEFTALT], KEY_F4), (false, 1), "a BitsOS room forwards Alt+F4");
    app.ws_new_kind(RoomKind::Windows);
    assert_eq!(app.room(), RoomKind::Windows);
    assert_eq!(combo(&mut app, &[KEY_LEFTALT], KEY_F4), (true, 0), "a Windows room takes Alt+F4");
    assert_eq!(combo(&mut app, &[], KEY_F4), (false, 1), "F4 alone is the program's");
    app.ws_switch(0);
    assert_eq!(combo(&mut app, &[KEY_LEFTALT], KEY_F4), (false, 1), "back in the BitsOS room: the program's again");
}

#[test]
fn alt_enter_reaches_the_program_in_both_kinds_and_ctrl_alt_return_stays_the_terminal() {
    let (_d, mut app) = new_app();
    app.ws_new_kind(RoomKind::Windows);
    for ws in [0, 1] {
        app.ws_switch(ws);
        for enter in [KEY_ENTER, KEY_KPENTER] {
            assert_eq!(combo(&mut app, &[KEY_LEFTALT], enter), (false, 1), "{:?}: Alt+{enter} is forwarded", app.room());
        }
        assert_eq!(combo(&mut app, &[KEY_LEFTCTRL, KEY_LEFTALT], KEY_ENTER), (true, 0), "{:?}: Ctrl+Alt+Return", app.room());
    }
}

#[test]
fn the_alt_tab_strip_shows_in_a_windows_room_until_alt_is_let_go() {
    let (_d, mut app) = new_app();
    key(&mut app, KEY_LEFTALT, true);
    key(&mut app, KEY_TAB, true);
    key(&mut app, KEY_TAB, false);
    assert!(!app.switcher.open, "a BitsOS room switches without a strip");
    key(&mut app, KEY_LEFTALT, false);
    app.ws_new_kind(RoomKind::Windows);
    key(&mut app, KEY_LEFTALT, true);
    for _ in 0..2 {
        key(&mut app, KEY_TAB, true);
        key(&mut app, KEY_TAB, false);
        assert!(app.switcher_shown(), "the strip stays while Alt is held");
    }
    let before = app.stats.keys_forwarded;
    key(&mut app, KEY_LEFTALT, false);
    assert!(!app.switcher.open, "letting go of Alt ends it");
    assert_eq!(app.stats.keys_forwarded, before, "a release counts no forwarded press");
    key(&mut app, KEY_LEFTALT, true);
    key(&mut app, KEY_TAB, true);
    key(&mut app, KEY_TAB, false);
    app.ws_switch(0);
    assert!(!app.switcher.open, "another workspace ends it");
    key(&mut app, KEY_LEFTALT, false);
}

const KEY_LEFTMETA: u32 = 125;
const KEY_E: u32 = 18;
const KEY_LEFTSHIFT: u32 = 42;

/// Wave 61: Win+E opens the file view in every room now (a BitsOS room has its look, step 55: the rule changed on
/// purpose); with Umschalt the key stays the program's. Win+E itself is not driven here: it would start this test
/// program as the file view (bitscomp starts its pages from its own executable); `room::opens_files` holds the
/// rule, files_bits_room_tests which look each room starts.
#[test]
fn win_shift_e_is_the_programs_in_a_bitsos_room() {
    let (_d, mut app) = new_app();
    assert_eq!(combo(&mut app, &[KEY_LEFTMETA, KEY_LEFTSHIFT], KEY_E), (false, 1), "Win+Umschalt+E is forwarded");
    assert!(app.spawned.is_empty() && app.pending_open.is_empty(), "and starts nothing");
    assert!(crate::room::opens_files(false, false, true, false, smithay::input::keyboard::Keysym::e));
}

//! W53: a program's first window that goes again while the program runs (an updater's or a splash window before
//! the real one) gives its start back: the "starting" mark (before `launch::LIMIT`) and the slot it took, so the
//! next window is placed as the start asked. With a real Wayland client (`wl_test_client`) and a real child.

use std::os::unix::process::CommandExt;

use crate::ClientState;
use crate::state::App;
use crate::wl_test_client::{Client, run_as};

fn state(app: &mut App) -> String {
    format!("open={} marks={}", app.pending_open.len(), app.launches.count())
}

/// A started program that still runs (`alive`) or has ended, with one open slot and its mark; `f` as the client
/// that speaks for it (its pid as the client's).
fn program<R: Send + 'static>(alive: bool, f: impl FnOnce(&mut Client) -> R + Send + 'static) -> R {
    let child = std::process::Command::new("sleep").arg("60").process_group(0).spawn().expect("sleep");
    let pid = child.id();
    let r = run_as(
        ClientState { pid: pid as i32, ..Default::default() },
        |app| {
            app.pending_open.push(crate::room_place::PendingOpen { pid, target: None, room: app.desk.active });
            app.launches.started(pid, crate::pacer::now());
            if alive {
                app.children.push((child, std::time::Instant::now()));
            }
        },
        state,
        f,
    );
    // SAFETY: kill on the pid of our own child; it ends the sleep this test started.
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    r
}

fn open_and_map(c: &mut Client, tag: usize) -> crate::wl_test_client::Win {
    let w = c.window(tag, None);
    c.rt().expect("initial commit");
    c.map(&w);
    w
}

#[test]
fn a_first_window_that_goes_gives_the_start_back_to_the_next_window() {
    let seen = program(true, |c| {
        let mut v = vec![c.ask()];
        let splash = open_and_map(c, 0);
        v.push(c.ask());
        c.close(splash);
        v.push(c.ask());
        let _real = open_and_map(c, 1);
        v.push(c.ask());
        v
    });
    assert_eq!(seen, ["open=1 marks=1", "open=0 marks=0", "open=1 marks=1", "open=0 marks=0"]);
}

#[test]
fn a_window_that_goes_beside_another_of_its_program_gives_nothing_back() {
    let seen = program(true, |c| {
        let first = open_and_map(c, 0);
        let _second = open_and_map(c, 1);
        c.close(first);
        c.ask()
    });
    assert_eq!(seen, "open=0 marks=0");
}

#[test]
fn the_window_of_a_program_that_ended_gives_nothing_back() {
    let seen = program(false, |c| {
        let w = open_and_map(c, 0);
        let mapped = c.ask();
        c.close(w);
        (mapped, c.ask())
    });
    assert_eq!(seen, ("open=0 marks=0".to_string(), "open=0 marks=0".to_string()));
}

/// A slot given back goes to the room its window sat in: here the start's room was closed (its windows moved to the
/// shown one) while the splash was up, so the real window opens in the room the splash had gone to.
#[test]
fn a_slot_given_back_follows_its_window_out_of_a_closed_room() {
    let child = std::process::Command::new("sleep").arg("60").process_group(0).spawn().expect("sleep");
    let pid = child.id();
    let mut asks = 0;
    let probe = move |app: &mut App| {
        asks += 1;
        if asks == 2 {
            assert!(app.ws_close_moving(1), "the start's room closes, its windows to the shown one");
        }
        let windows = app.all_windows();
        let rooms: Vec<_> = windows.iter().map(|w| app.room_holding(w)).collect();
        let open: Vec<_> = app.pending_open.iter().map(|p| p.room).collect();
        format!("rooms={} windows={rooms:?} open={open:?}", app.ws_count())
    };
    let seen = run_as(
        ClientState { pid: pid as i32, ..Default::default() },
        |app| {
            app.ws_new();
            app.ws_switch(0);
            app.pending_open.push(crate::room_place::PendingOpen { pid, target: None, room: 1 });
            app.launches.started(pid, crate::pacer::now());
            app.children.push((child, std::time::Instant::now()));
        },
        probe,
        |c| {
            let splash = open_and_map(c, 0);
            let mut v = vec![c.ask(), c.ask()];
            c.close(splash);
            v.push(c.ask());
            let _real = open_and_map(c, 1);
            v.push(c.ask());
            v
        },
    );
    // SAFETY: kill on the pid of our own child; it ends the sleep this test started.
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    assert_eq!(
        seen,
        [
            "rooms=2 windows=[Some(1)] open=[]",
            "rooms=1 windows=[Some(0)] open=[]",
            "rooms=1 windows=[] open=[0]",
            "rooms=1 windows=[Some(0)] open=[]",
        ]
    );
}

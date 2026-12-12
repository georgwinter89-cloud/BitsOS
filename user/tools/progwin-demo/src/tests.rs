use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use progwin::msg::{decode, encode};
use progwin::{Event, ToDesk, ToProg};

use super::*;

fn read_desk(s: &mut UnixStream) -> ToDesk {
    let mut len = [0u8; 4];
    s.read_exact(&mut len).unwrap();
    let mut body = vec![0u8; u32::from_le_bytes(len) as usize];
    s.read_exact(&mut body).unwrap();
    decode(&body).unwrap()
}

/// A click shows on the part clicked: the toggle, the tab, the row follow it, and the echo says what came.
#[test]
fn the_clicked_part_follows_and_the_echo_says_it() {
    let look = first();
    let p = patches(&look, &Event::Toggled { id: "pinned".into(), on: true });
    assert_eq!(p[0], Node::Text { id: "echo".into(), text: "pinned: an".into(), role: Role::Muted });
    assert!(matches!(&p[1], Node::Toggle { id, on: true, .. } if id == "pinned"));
    let p = patches(&look, &Event::RowChosen { id: "notes".into(), row: 7 });
    assert!(matches!(&p[1], Node::List { selected: Some(7), .. }));
    // The side bar holds the echo: one patch, the echo inside it.
    let p = patches(&look, &Event::TabChosen { id: "side".into(), index: 1 });
    assert_eq!(p.len(), 1);
    assert!(matches!(&p[0], Node::Side { chosen: 1, .. }));
    assert!(matches!(p[0].find("echo"), Some(Node::Text { text, .. }) if text == "Reiter 1 in side"));
    let p = patches(&look, &Event::Pressed { id: "clear".into() });
    assert!(matches!(&p[1], Node::Confirm { id, .. } if id == "ask"), "Alle löschen asks again");
    assert_eq!(patches(&look, &Event::Key { key: "F5".into(), text: String::new(), ctrl: false, alt: false, shift: false }).len(), 1);
}

/// Over a real line: the hello names the window, the first look is the sample, each event comes back as its
/// echo patch (and on stdout), and "closed" ends the program cleanly.
#[test]
fn the_demo_echoes_every_event_and_ends_on_close() {
    let (ours, mut desk) = UnixStream::pair().unwrap();
    let t = std::thread::spawn(move || {
        let mut c = progwin::Client::over(ours, WINDOW).unwrap();
        let mut out = Vec::new();
        run(&mut c, &mut out).map(|()| String::from_utf8(out).unwrap())
    });
    assert_eq!(read_desk(&mut desk), ToDesk::Hello { version: progwin::VERSION, window: WINDOW.into() });
    desk.write_all(&encode(&ToProg::Hello { version: progwin::VERSION })).unwrap();
    assert_eq!(read_desk(&mut desk), ToDesk::Look(first()));
    let events = vec![
        Event::Pressed { id: "add".into() },
        Event::RowChosen { id: "notes".into(), row: 3 },
        Event::TabChosen { id: "tabs".into(), index: 2 },
        Event::TabChosen { id: "side".into(), index: 1 },
        Event::Toggled { id: "pinned".into(), on: true },
        Event::FieldChanged { id: "note".into(), text: "Brot".into() },
        Event::FieldSubmitted { id: "note".into(), text: "Brot".into() },
        Event::Answered { id: "ask".into(), ok: false },
        Event::Key { key: "F5".into(), text: String::new(), ctrl: false, alt: false, shift: false },
        Event::Geometry { width: 1200, height: 800, scale_percent: 125, dark: true },
        Event::ImageFailed { id: "pixel".into(), why: "kein PNG".into() },
    ];
    for e in &events {
        desk.write_all(&encode(&ToProg::Event(e.clone()))).unwrap();
        for want in patches(&first(), e) {
            match read_desk(&mut desk) {
                ToDesk::Patch(p) => assert_eq!(p.id(), want.id(), "{e:?}"),
                m => panic!("{e:?}: {m:?}"),
            }
        }
    }
    desk.write_all(&encode(&ToProg::Event(Event::Closed))).unwrap();
    let out = t.join().unwrap().expect("closed is a clean end");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), events.len() + 1);
    assert_eq!(lines[0], "gedrückt: add");
    assert_eq!(*lines.last().unwrap(), "geschlossen");
}

/// bitscomp's bye ends the program with bitscomp's reason.
#[test]
fn a_bye_ends_it_with_the_reason() {
    let (ours, mut desk) = UnixStream::pair().unwrap();
    let t = std::thread::spawn(move || progwin::Client::over(ours, WINDOW).map(|_| ()));
    assert!(matches!(read_desk(&mut desk), ToDesk::Hello { .. }));
    desk.write_all(&encode(&ToProg::Bye { why: "nicht erlaubt".into() })).unwrap();
    assert_eq!(t.join().unwrap(), Err("nicht erlaubt".into()));
}

//! Wave 62: the relay offer with a real Wayland client (`wl_test_client`), both ways: a text copied in a Windows
//! room is read in a BitsOS room with its path in the Linux form and the other way in the Windows form, a file
//! list passes as it is, and the same offer read in the first room again passes unchanged. The client is the
//! copying and the pasting program at once (Smithay offers a program nothing new when the keyboard goes to its
//! other window; only bitscomp's offer comes then). The owner is never asked for anything but a paste, also when
//! it offers the empty kind. A text kind spelled otherwise is converted too. An X program's copy (its App half,
//! no X server) is offered again in the other room. Then the relay's pipes alone, with a text longer than any path.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use wayland_client::protocol::wl_data_offer::WlDataOffer;

use crate::ClientState;
use crate::room::RoomKind;
use crate::wl_test_client::{Client, run_as};

const COPIED: &[u8] = b"D:\\Bilder\\Hafen.jpg";
const URIS: &str = "text/uri-list";
const TEXT: &str = "text/plain;charset=utf-8";
/// The owner's kinds: a text kind first, a file list among them.
const KINDS: &[&str] = &[TEXT, URIS];

/// What the client reads of `offer` as `mime`, its own source answering with `answer` (through bitscomp).
fn paste(c: &mut Client, offer: &WlDataOffer, mime: &str, answer: &[u8]) -> Vec<u8> {
    let (mut r, w) = std::io::pipe().expect("pipe");
    offer.receive(mime.into(), w.as_fd());
    drop(w);
    crate::xsel::nonblocking(&r).expect("a pipe read without waiting");
    let (mut got, mut buf, start) = (Vec::new(), [0u8; 256], Instant::now());
    loop {
        c.rt().expect("a round trip");
        for (m, fd) in c.seen.sends.drain(..) {
            assert_eq!(m, mime, "the source is asked for the kind the paste asked");
            std::fs::File::from(fd).write_all(answer).expect("the source writes");
        }
        match r.read(&mut buf) {
            Ok(0) => return got,
            Ok(n) => got.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => panic!("reading the paste: {e}"),
        }
        assert!(start.elapsed() < Duration::from_secs(20), "the paste did not end; got {got:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn last_offer(c: &Client) -> WlDataOffer {
    c.seen.selections.last().cloned().flatten().expect("a selection")
}

/// What a program reads of a text copied in room `from` (with the owner's `kinds`, the text kind first): in that
/// room, in a new room of kind `to` as text and as a file list, and in the first room again with the same offer.
/// Each probe tells the keyboard's room and the form a program's paste takes there.
fn across(from: RoomKind, to: RoomKind, copied: &'static [u8], kinds: &'static [&'static str]) -> [Vec<u8>; 4] {
    let text = kinds[0];
    let mut step = 0;
    let probe = move |app: &mut crate::state::App| {
        step += 1;
        match step {
            1 => {
                app.ws_new_kind(to);
            }
            3 => {
                app.ws_switch(0);
            }
            _ => {}
        }
        format!("{:?} {:?}", app.focus_room(), app.clip_form_pasting(text))
    };
    let setup = move |app: &mut crate::state::App| app.desk.kinds[0] = from;
    let to_form = match to {
        RoomKind::BitsOs => "Some(Linux)",
        RoomKind::Windows => "Some(Windows)",
    };
    run_as(ClientState::default(), setup, probe, move |c| {
        let a = c.window(1, None);
        c.rt().expect("configure");
        c.map(&a);
        let (dev, src) = c.data_device(kinds);
        c.rt().expect("the window has the keyboard");
        dev.set_selection(Some(&src), 0);
        c.rt().expect("the selection is set");
        let first = last_offer(c);
        let own = paste(c, &first, text, copied);
        // A new room of the other kind is shown; its first window takes the keyboard.
        c.ask();
        let b = c.window(2, None);
        c.rt().expect("configure");
        c.map(&b);
        c.rt().expect("the second window has the keyboard");
        assert_eq!(c.ask(), format!("Some({to:?}) {to_form}"), "the paste there takes the other room's form");
        assert!(c.seen.sends.is_empty(), "the owner is asked nothing when the keyboard moves: {:?}", c.seen.sends);
        let offer = last_offer(c);
        assert_ne!(offer, first, "a new offer came with the keyboard");
        let owners: Vec<String> = kinds.iter().map(|k| k.to_string()).collect();
        let offered = c.seen.offers.iter().find(|(o, _)| *o == offer).map(|(_, k)| k.clone());
        assert_eq!(offered, Some(owners), "bitscomp's offer has the owner's kinds");
        let other = paste(c, &offer, text, copied);
        let uris = paste(c, &offer, URIS, copied);
        // Back to the first room: its window takes the keyboard when the layout is applied, after this answer.
        c.ask();
        assert_eq!(c.ask(), format!("Some({from:?}) None"), "in its own room a paste is not converted");
        let back = paste(c, &offer, text, copied);
        [own, other, uris, back]
    })
}

/// A `D:\` path copied in a Windows room reaches a real client in a BitsOS room in the Linux form (the relay).
#[test]
fn a_path_copied_in_a_windows_room_is_pasted_in_the_linux_form_in_a_bitsos_room() {
    let [windows, bitsos, uris, back] = across(RoomKind::Windows, RoomKind::BitsOs, COPIED, KINDS);
    assert_eq!(windows, COPIED, "in its own room the copy is pasted as it is");
    assert_eq!(bitsos, b"/data/Bilder/Hafen.jpg");
    assert_eq!(uris, COPIED, "a file list is not converted");
    assert_eq!(back, COPIED, "the form is the room's at the paste");
}

/// A path copied in a BitsOS room reaches a real client in a Windows room in the Windows form (the relay).
#[test]
fn a_path_copied_in_a_bitsos_room_is_pasted_in_the_windows_form_in_a_windows_room() {
    const LINUX: &[u8] = b"/data/Bilder/Hafen.jpg";
    let [bitsos, windows, uris, back] = across(RoomKind::BitsOs, RoomKind::Windows, LINUX, KINDS);
    assert_eq!(bitsos, LINUX, "in its own room the copy is pasted as it is");
    assert_eq!(windows, b"D:\\Bilder\\Hafen.jpg");
    assert_eq!(uris, LINUX, "a file list is not converted");
    assert_eq!(back, LINUX, "the form is the room's at the paste");
}

/// A program that spells the text kind its own way (`text/plain; charset=UTF-8`) has its path converted too.
#[test]
fn a_text_kind_spelled_otherwise_is_converted_too() {
    let [windows, bitsos, uris, back] = across(RoomKind::Windows, RoomKind::BitsOs, COPIED, &["text/plain; charset=UTF-8", URIS]);
    assert_eq!((windows.as_slice(), bitsos.as_slice()), (COPIED, b"/data/Bilder/Hafen.jpg".as_slice()));
    assert_eq!((uris.as_slice(), back.as_slice()), (COPIED, COPIED));
}

/// An owner that offers the empty kind too is still asked nothing when the keyboard moves (bitscomp asks Smithay
/// whether there is an owner with a kind the owner does not offer; `across` fails on any other ask).
#[test]
fn an_owner_offering_the_empty_kind_is_asked_nothing_either() {
    let [windows, bitsos, uris, back] = across(RoomKind::Windows, RoomKind::BitsOs, COPIED, &[TEXT, "", URIS]);
    assert_eq!((windows.as_slice(), bitsos.as_slice()), (COPIED, b"/data/Bilder/Hafen.jpg".as_slice()));
    assert_eq!((uris.as_slice(), back.as_slice()), (COPIED, COPIED));
}

/// An X program's copy (`x_owner_published`, as the X bridge calls it once it knows the owner's kinds) keeps the
/// room of the window with the keyboard; a program of the other room is offered it again by bitscomp, and its
/// paste takes that room's form. No X server runs: the paste itself would need one and is not read here.
#[test]
fn an_x_programs_copy_is_offered_again_in_the_other_room() {
    let mut step = 0;
    let probe = move |app: &mut crate::state::App| {
        step += 1;
        match step {
            1 => app.x_owner_published(KINDS.iter().map(|k| k.to_string()).collect()),
            2 => {
                app.ws_new_kind(RoomKind::BitsOs);
            }
            _ => {}
        }
        format!("{:?} {:?} {:?}", app.clip.from, app.focus_room(), app.clip_form_pasting(TEXT))
    };
    let setup = |app: &mut crate::state::App| app.desk.kinds[0] = RoomKind::Windows;
    run_as(ClientState::default(), setup, probe, |c| {
        let a = c.window(1, None);
        c.rt().expect("configure");
        c.map(&a);
        let _device = c.data_device(&[]);
        c.rt().expect("the window has the keyboard");
        assert_eq!(c.ask(), "Some(Windows) Some(Windows) None", "the copy keeps the keyboard's room");
        c.rt().expect("Smithay's offer of the X copy");
        let first = last_offer(c);
        // A new BitsOS room is shown; its first window takes the keyboard.
        c.ask();
        let b = c.window(2, None);
        c.rt().expect("configure");
        c.map(&b);
        c.rt().expect("the second window has the keyboard");
        assert_eq!(c.ask(), "Some(Windows) Some(BitsOs) Some(Linux)", "the paste there takes the Linux form");
        let offer = last_offer(c);
        assert_ne!(offer, first, "bitscomp's offer came with the keyboard");
        let offered = c.seen.offers.iter().find(|(o, _)| *o == offer).map(|(_, k)| k.clone());
        assert_eq!(offered, Some(KINDS.iter().map(|k| k.to_string()).collect()), "bitscomp's offer has the X owner's kinds");
    });
}

/// What `pass` writes on of `text`, given by its owner in pieces of `piece` bytes, by the time the owner closes
/// (`open`: the owner keeps its pipe open until the program has read that much, or 20 s are over).
fn passed(text: Vec<u8>, piece: usize, open: Option<usize>) -> Vec<u8> {
    let (rd, mut owner) = std::io::pipe().expect("the owner's pipe");
    let (mut got, to) = std::io::pipe().expect("the program's pipe");
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let mut done = Some(done);
    let writer = std::thread::spawn(move || {
        for p in text.chunks(piece) {
            owner.write_all(p).expect("the owner writes");
        }
        if open.is_some() {
            if let Err(e) = wait.recv_timeout(Duration::from_secs(20)) {
                eprintln!("the owner closes without the program's word: {e}");
            }
        }
    });
    let relay = std::thread::spawn(move || super::pass(rd, to.into(), laufwerke::Form::Linux));
    crate::xsel::nonblocking(&got).expect("a pipe read without waiting");
    let (mut out, mut buf, start) = (Vec::new(), [0u8; 16384], Instant::now());
    loop {
        match got.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("reading the paste: {e}"),
        }
        if (open.is_some_and(|n| out.len() >= n) || start.elapsed() > Duration::from_secs(20))
            && let Some(d) = done.take()
        {
            d.send(()).expect("the owner waits");
        }
    }
    writer.join().expect("the owner");
    relay.join().expect("the relay");
    out
}

/// A path is converted however its owner hands it over. A text longer than any path goes on whole and as it
/// was, even one that starts as a path, and while its owner still holds the clipboard open: bitscomp holds only
/// its start while it decides, never the whole text.
#[test]
fn a_text_longer_than_any_path_goes_on_as_it_comes() {
    assert_eq!(passed(COPIED.to_vec(), 3, None), b"/data/Bilder/Hafen.jpg");
    let mut long = COPIED.to_vec();
    long.extend(std::iter::repeat_n(b'a', 4 * laufwerke::PATH_TEXT_MAX));
    let start = Instant::now();
    let out = passed(long.clone(), 16384, Some(long.len()));
    assert!(out == long, "{} bytes passed of {}", out.len(), long.len());
    assert!(start.elapsed() < Duration::from_secs(10), "the program read it all only once the owner closed");
}

/// A long text whose owner stops giving after it was passed on in part: the program has what came, and the
/// journal says the paste was cut short (the program cannot tell).
#[test]
fn a_long_text_whose_owner_stalls_is_said_to_be_cut() {
    let journal = crate::report::tests::capture();
    let long = vec![b'a'; 2 * laufwerke::PATH_TEXT_MAX];
    let (rd, mut owner) = std::io::pipe().expect("the owner's pipe");
    let (mut got, to) = std::io::pipe().expect("the program's pipe");
    // The owner writes it all and keeps its end open: the relay (on this thread, whose journal is captured) gives
    // up after TRANSFER_IDLE.
    let feed = long.clone();
    let writer = std::thread::spawn(move || {
        owner.write_all(&feed).expect("the owner writes");
        owner
    });
    let program = std::thread::spawn(move || {
        let mut out = Vec::new();
        got.read_to_end(&mut out).expect("the paste");
        out
    });
    super::pass(rd, to.into(), laufwerke::Form::Linux);
    let out = program.join().expect("the program");
    drop(writer.join().expect("the owner"));
    assert!(out == long, "{} bytes passed of {}", out.len(), long.len());
    let lines = crate::report::tests::lines(&journal);
    assert!(lines.iter().any(|l| l.contains("clip.relay_cut") && l.contains("Slow")), "{lines:?}");
}

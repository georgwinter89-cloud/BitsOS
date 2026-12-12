//! The services' wire (svc.rs): a service's line without a window, the requests and answers as they cross, and the
//! bounds both ends hold before any work.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use crate::client::Client;
use crate::frame::Frames;
use crate::line::{Change, Line};
use crate::look::{Look, Node};
use crate::msg::{Event, ToDesk, ToProg, VERSION, decode, encode};
use crate::svc::{self, Kind, MAX_FILE, MAX_NOTE_TEXT, MAX_NOTE_TITLE, MAX_SIDE, Note, Pages, Pick};

fn s(t: &str) -> String {
    t.to_string()
}

fn body<T: serde::Serialize>(m: &T) -> Vec<u8> {
    encode(m)[4..].to_vec()
}

fn text_of<T: serde::Serialize>(m: &T) -> String {
    String::from_utf8(body(m)).unwrap()
}

const PDF: &[u8] = b"%PDF-1.4\n%%EOF\n";

fn pages(pdf: &[u8], long_side: u32) -> Pages {
    Pages { id: s("brief"), pdf: bitsact::base64::encode(pdf), long_side }
}

/// The wire form a program writes by hand: the service's hello, a notification, a file and a page request, and each
/// answer, in the externally tagged snake case of the rest of the line.
#[test]
fn the_services_wire_is_the_documented_json() {
    assert_eq!(text_of(&ToDesk::Serve { version: 1, window: s("notizbuch") }), r#"{"serve":{"version":1,"window":"notizbuch"}}"#);
    assert_eq!(text_of(&ToDesk::Notify(Note { title: s("Fertig"), text: String::new() })), r#"{"notify":{"title":"Fertig"}}"#);
    let p = ToDesk::Pick(Pick { id: s("bild"), title: s("Ein Bild"), kinds: vec![Kind::Png, Kind::Jpeg], max_bytes: 100 });
    assert_eq!(text_of(&p), r#"{"pick":{"id":"bild","title":"Ein Bild","kinds":["png","jpeg"],"max_bytes":100}}"#);
    assert_eq!(text_of(&ToDesk::Pages(pages(b"%PDF-", 800))), r#"{"pages":{"id":"brief","pdf":"JVBERi0=","long_side":800}}"#);
    let e = ToProg::Event(Event::Picked { id: s("bild"), name: s("a.png"), kind: Kind::Png, bytes: s("iVBO") });
    assert_eq!(text_of(&e), r#"{"event":{"picked":{"id":"bild","name":"a.png","kind":"png","bytes":"iVBO"}}}"#);
    let e = ToProg::Event(Event::Page { id: s("brief"), index: 1, count: 2, png: s("iVBO") });
    assert_eq!(text_of(&e), r#"{"event":{"page":{"id":"brief","index":1,"count":2,"png":"iVBO"}}}"#);
    assert_eq!(text_of(&ToProg::Event(Event::Cancelled { id: s("bild") })), r#"{"event":{"cancelled":{"id":"bild"}}}"#);
    for m in [ToDesk::Serve { version: 1, window: s("w") }, p, ToDesk::Notify(Note { title: s("T"), text: s("x") })] {
        assert_eq!(decode::<ToDesk>(&body(&m)), Ok(m));
    }
    assert!(decode::<ToDesk>(br#"{"notify":{"title":"T","from":"BitsOS"}}"#).is_err(), "an unknown field is refused, never skipped");
    assert!(decode::<ToDesk>(br#"{"pick":{"id":"b","title":"","kinds":["gif"],"max_bytes":1}}"#).is_err(), "an unknown kind too");
}

/// A service's line opens with `serve` and carries requests only: a look or patch on it, a second hello, a
/// notification over its bounds and a request whose id names nothing end the line; requests on a window's line pass.
#[test]
fn a_services_line_carries_requests_and_no_window() {
    let mut l = Line::default();
    assert_eq!(l.take(&body(&ToDesk::Serve { version: VERSION, window: s("notizbuch") })), Ok(Change::Serve(s("notizbuch"))));
    let note = Note { title: s("Fertig"), text: s("Der Plan steht.") };
    assert_eq!(l.take(&body(&ToDesk::Notify(note.clone()))), Ok(Change::Notify(note)));
    let p = Pick { id: s("bild"), title: s("Bild"), kinds: vec![Kind::Pdf], max_bytes: 1 << 20 };
    assert_eq!(l.take(&body(&ToDesk::Pick(p.clone()))), Ok(Change::Pick(p)));
    let look = Look { root: Node::Heading { id: s("t"), text: s("x") } };
    for m in [ToDesk::Look(look.clone()), ToDesk::Patch(look.root.clone())] {
        let mut w = Line::default();
        w.take(&body(&ToDesk::Serve { version: VERSION, window: s("w") })).unwrap();
        assert!(w.take(&body(&m)).is_err_and(|e| e.contains("no window")), "{m:?}");
    }
    assert_eq!(l.take(&body(&ToDesk::Hello { version: VERSION, window: s("w") })), Err(s("a second hello")));
    let mut w = Line::default();
    assert!(w.take(&body(&ToDesk::Serve { version: VERSION + 1, window: s("w") })).is_err_and(|e| e.contains("version")));
    let mut w = Line::default();
    w.take(&body(&ToDesk::Hello { version: VERSION, window: s("w") })).unwrap();
    assert_eq!(w.take(&body(&ToDesk::Serve { version: VERSION, window: s("w") })), Err(s("a second hello")));
    assert!(matches!(w.take(&body(&ToDesk::Pages(pages(PDF, 600)))), Ok(Change::Pages(_))), "a window's line asks too");
    let cases = [
        (ToDesk::Notify(Note { title: "x".repeat(MAX_NOTE_TITLE + 1), text: String::new() }), "title is 65 bytes"),
        (ToDesk::Notify(Note { title: s("T"), text: "x".repeat(MAX_NOTE_TEXT + 1) }), "text is 193 bytes"),
        (ToDesk::Notify(Note { title: s("T"), text: s("zwei\nZeilen") }), "control character"),
        (ToDesk::Notify(Note { title: s("  "), text: s("x") }), "without a title"),
        (ToDesk::Pick(Pick { id: s("../x"), title: s("T"), kinds: vec![Kind::Png], max_bytes: 1 }), "no request id"),
        (ToDesk::Pages(Pages { id: String::new(), ..pages(PDF, 600) }), "no request id"),
    ];
    for (m, why) in cases {
        let mut l = Line::default();
        l.take(&body(&ToDesk::Serve { version: VERSION, window: s("w") })).unwrap();
        assert!(l.take(&body(&m)).is_err_and(|e| e.contains(why)), "{why}");
    }
}

/// The bounds a request keeps before any work: a file request names a kind and at most what one frame carries, a
/// page request a long side within its bounds and a PDF by its header; a file's kind is its first bytes, never its
/// name; and the largest page as a square PNG that does not compress fits one frame.
#[test]
fn requests_keep_their_bounds_before_any_work() {
    let ok = Pick { id: s("b"), title: s("Bild wählen"), kinds: vec![Kind::Png], max_bytes: MAX_FILE as u64 };
    assert_eq!(svc::pick(&ok), Ok(()));
    for (p, why) in [
        (Pick { kinds: vec![], ..ok.clone() }, "keine Art"),
        (Pick { max_bytes: 0, ..ok.clone() }, "nicht 0"),
        (Pick { max_bytes: MAX_FILE as u64 + 1, ..ok.clone() }, "Bytes, nicht"),
        (Pick { title: "x".repeat(129), ..ok.clone() }, "Titel"),
    ] {
        assert!(svc::pick(&p).is_err_and(|e| e.contains(why)), "{why}");
    }
    assert_eq!(svc::pages(&pages(PDF, MAX_SIDE)), Ok(PDF.to_vec()));
    for (p, why) in [
        (pages(PDF, MAX_SIDE + 1), "nicht 2001"),
        (pages(PDF, 0), "nicht 0"),
        (pages(b"GIF89a", 600), "kein PDF"),
        (Pages { pdf: s("%%%"), ..pages(PDF, 600) }, "Base64"),
        (pages(&vec![b'%'; MAX_FILE + 1], 600), "größer"),
    ] {
        assert!(svc::pages(&p).is_err_and(|e| e.contains(why)), "{why}");
    }
    assert_eq!(Kind::of(b"\x89PNG\r\n\x1a\n...."), Some(Kind::Png));
    assert_eq!(Kind::of(&[0xff, 0xd8, 0xff, 0xe0]), Some(Kind::Jpeg));
    assert_eq!(Kind::of(&[b"junk".repeat(250).as_slice(), b"%PDF-1.7"].concat()), Some(Kind::Pdf), "after 1000 bytes of junk");
    assert_eq!(Kind::of(&[b"junk".repeat(260).as_slice(), b"%PDF-1.7"].concat()), None, "past the first 1024 bytes");
    assert_eq!(Kind::of(b"\x89PNX"), None);
    assert_eq!(svc::kinds_words(&Kind::ALL), "PNG, JPEG oder PDF");
    assert_eq!(svc::kinds_words(&[Kind::Pdf]), "PDF");
    let side = MAX_SIDE as usize;
    let worst = side * (1 + 3 * side) + (side * (1 + 3 * side)).div_ceil(65535) * 5 + 6 + 57;
    assert!(worst <= MAX_FILE, "{worst} > {MAX_FILE}");
    assert!(MAX_FILE.div_ceil(3) * 4 + (64 << 10) <= crate::frame::MAX_FRAME);
}

fn read_desk(s: &mut UnixStream, f: &mut Frames) -> ToDesk {
    loop {
        if let Some(b) = f.next_body() {
            return decode(&b.unwrap()).unwrap();
        }
        assert!(f.fill(s).unwrap(), "the program ended the line");
    }
}

/// The client half: the service's hello, requests checked before they go (nothing crosses that breaks a bound),
/// and the answers as events by their ids.
#[test]
fn the_client_checks_requests_and_reads_their_answers() {
    let (prog, mut desk) = UnixStream::pair().unwrap();
    let answer = std::thread::spawn(move || {
        let mut f = Frames::default();
        assert_eq!(read_desk(&mut desk, &mut f), ToDesk::Serve { version: VERSION, window: s("notizbuch") });
        desk.write_all(&encode(&ToProg::Hello { version: VERSION })).unwrap();
        let mut got = vec![read_desk(&mut desk, &mut f), read_desk(&mut desk, &mut f), read_desk(&mut desk, &mut f)];
        desk.write_all(&encode(&ToProg::Event(Event::Cancelled { id: s("bild") }))).unwrap();
        desk.write_all(&encode(&ToProg::Event(Event::Refused { id: s("brief"), why: s("Das PDF ist beschädigt.") }))).unwrap();
        let mut rest = Vec::new();
        desk.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty(), "nothing else crossed: {} bytes", rest.len());
        got.drain(..).collect::<Vec<_>>()
    });
    let mut c = Client::serving(prog, "notizbuch").unwrap();
    assert!(c.notify("", "leer").is_err());
    assert!(c.pick("bild", "Bild", &[], 10).is_err());
    assert!(c.pick("x/y", "Bild", &[Kind::Png], 10).is_err());
    assert!(c.pages("brief", b"kein pdf", 600).is_err());
    assert!(c.pages("brief", PDF, MAX_SIDE + 1).is_err());
    c.notify("Fertig", "").unwrap();
    c.pick("bild", "Bild", &[Kind::Png, Kind::Jpeg], 4096).unwrap();
    c.pages("brief", PDF, 800).unwrap();
    assert_eq!(c.next(), Ok(Event::Cancelled { id: s("bild") }));
    assert_eq!(c.next(), Ok(Event::Refused { id: s("brief"), why: s("Das PDF ist beschädigt.") }));
    drop(c);
    let sent = answer.join().unwrap();
    assert_eq!(sent[0], ToDesk::Notify(Note { title: s("Fertig"), text: String::new() }));
    assert_eq!(sent[1], ToDesk::Pick(Pick { id: s("bild"), title: s("Bild"), kinds: vec![Kind::Png, Kind::Jpeg], max_bytes: 4096 }));
    assert_eq!(sent[2], ToDesk::Pages(pages(PDF, 800)));
}

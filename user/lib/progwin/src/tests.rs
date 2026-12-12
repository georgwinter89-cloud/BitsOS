//! The wire of program windows: every part and every event crosses unchanged, the frame is cut right however the
//! bytes come, and everything a hostile or broken program can send is refused with a reason.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use crate::check::{self, MAX_DEPTH, MAX_PARTS, MAX_ROWS, MAX_TEXT};
use crate::frame::{Frames, MAX_FRAME};
use crate::line::{Change, Line};
use crate::look::{ListRow, Look, Node, Role, Source};
use crate::msg::{Event, ToDesk, ToProg, VERSION, decode, encode};
use crate::sample;

fn s(t: &str) -> String {
    t.to_string()
}

/// The place of a part's kind among all kinds: exhaustive, so a new kind does not compile until it is counted.
fn kind_no(n: &Node) -> usize {
    match n {
        Node::Column { .. } => 0,
        Node::Row { .. } => 1,
        Node::Scroll { .. } => 2,
        Node::Card { .. } => 3,
        Node::Heading { .. } => 4,
        Node::Text { .. } => 5,
        Node::Number { .. } => 6,
        Node::Badge { .. } => 7,
        Node::Button { .. } => 8,
        Node::IconButton { .. } => 9,
        Node::Toggle { .. } => 10,
        Node::Field { .. } => 11,
        Node::List { .. } => 12,
        Node::Tabs { .. } => 13,
        Node::Side { .. } => 14,
        Node::Image { .. } => 15,
        Node::Progress { .. } => 16,
        Node::Empty { .. } => 17,
        Node::Confirm { .. } => 18,
    }
}
const KINDS: usize = 19;

fn event_no(e: &Event) -> usize {
    match e {
        Event::Pressed { .. } => 0,
        Event::RowChosen { .. } => 1,
        Event::TabChosen { .. } => 2,
        Event::Toggled { .. } => 3,
        Event::FieldChanged { .. } => 4,
        Event::FieldSubmitted { .. } => 5,
        Event::Answered { .. } => 6,
        Event::Key { .. } => 7,
        Event::Geometry { .. } => 8,
        Event::ImageFailed { .. } => 9,
        Event::Closed => 10,
        Event::Picked { .. } => 11,
        Event::Page { .. } => 12,
        Event::Cancelled { .. } => 13,
        Event::Refused { .. } => 14,
    }
}
const EVENTS: usize = 15;

/// One of every event.
fn events() -> Vec<Event> {
    vec![
        Event::Pressed { id: s("add") },
        Event::RowChosen { id: s("notes"), row: 3 },
        Event::TabChosen { id: s("tabs"), index: 2 },
        Event::Toggled { id: s("pinned"), on: true },
        Event::FieldChanged { id: s("note"), text: s("Brot") },
        Event::FieldSubmitted { id: s("note"), text: s("Brot") },
        Event::Answered { id: s("ask"), ok: false },
        Event::Key { key: s("F5"), text: String::new(), ctrl: false, alt: false, shift: false },
        Event::Geometry { width: 1200, height: 800, scale_percent: 125, dark: true },
        Event::ImageFailed { id: s("pixel"), why: s("kein PNG") },
        Event::Closed,
        Event::Picked { id: s("brief"), name: s("blatt.pdf"), kind: crate::Kind::Pdf, bytes: s("JVBERi0=") },
        Event::Page { id: s("brief"), index: 0, count: 2, png: s("iVBORw==") },
        Event::Cancelled { id: s("brief") },
        Event::Refused { id: s("brief"), why: s("Das PDF ist beschädigt.") },
    ]
}

/// One body as a frame, written by hand: the length the reader must find.
fn frame(body: &[u8]) -> Vec<u8> {
    let mut v = (body.len() as u32).to_le_bytes().to_vec();
    v.extend_from_slice(body);
    v
}

fn hello(l: &mut Line) {
    assert_eq!(l.take(&body(&ToDesk::Hello { version: VERSION, window: s("notizen") })), Ok(Change::Hello(s("notizen"))));
}

fn body<T: serde::Serialize>(m: &T) -> Vec<u8> {
    encode(m)[4..].to_vec()
}

/// The sample window holds every kind of part and the sample events every kind of event, and the sample keeps every
/// limit (the test program shows it as it is).
#[test]
fn every_kind_is_in_the_sample() {
    let l = sample::look("");
    let mut seen = [false; KINDS];
    l.root.walk(&mut |n, _| seen[kind_no(n)] = true);
    assert!(seen.iter().all(|x| *x), "kinds missing from the sample: {:?}", seen.iter().enumerate().filter(|(_, x)| !**x).map(|(i, _)| i).collect::<Vec<_>>());
    let mut ev = [false; EVENTS];
    for e in events() {
        ev[event_no(&e)] = true;
    }
    assert!(ev.iter().all(|x| *x), "events missing from the sample");
    check::check(&l).unwrap();
}

/// Every part (as a whole look and as a patch of itself), every event and every message of the line decode to what
/// was encoded.
#[test]
fn every_part_and_event_crosses_unchanged() {
    let look = sample::look("Fenster 1200x800");
    let m = ToDesk::Look(look.clone());
    assert_eq!(decode::<ToDesk>(&body(&m)), Ok(m));
    let mut n = 0;
    look.root.walk(&mut |part, _| {
        let p = ToDesk::Patch(part.clone());
        assert_eq!(decode::<ToDesk>(&body(&p)), Ok(p), "{}", part.id());
        n += 1;
    });
    assert!(n >= KINDS);
    for e in events() {
        assert!(!sample::echo_line(&e).is_empty());
        let m = ToProg::Event(e);
        assert_eq!(decode::<ToProg>(&body(&m)), Ok(m));
    }
    for m in [ToProg::Hello { version: VERSION }, ToProg::Bye { why: s("abgelehnt") }] {
        assert_eq!(decode::<ToProg>(&body(&m)), Ok(m));
    }
    let h = ToDesk::Hello { version: VERSION, window: s("notizen") };
    assert_eq!(decode::<ToDesk>(&body(&h)), Ok(h));
}

/// The wire's form is the spec's (FP-1's spec, section 2.1, shows it): snake-case kinds, roles by name, defaults left out.
#[test]
fn the_wire_reads_as_the_spec_shows_it() {
    let b = Node::Button { id: s("add"), text: s("Hinzufügen"), role: Role::Accent, enabled: true };
    assert_eq!(serde_json::to_string(&b).unwrap(), r#"{"button":{"id":"add","text":"Hinzufügen","role":"accent"}}"#);
    let e = ToProg::Event(Event::RowChosen { id: s("notes"), row: 3 });
    assert_eq!(serde_json::to_string(&e).unwrap(), r#"{"event":{"row_chosen":{"id":"notes","row":3}}}"#);
    assert_eq!(serde_json::to_string(&ToProg::Event(Event::Closed)).unwrap(), r#"{"event":"closed"}"#);
    let t: Node = serde_json::from_str(r#"{"text":{"id":"t","text":"x"}}"#).unwrap();
    assert_eq!(t, Node::Text { id: s("t"), text: s("x"), role: Role::Plain });
}

/// A reader that gives one byte per read.
struct Drip<'a>(&'a [u8]);

impl Read for Drip<'_> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let Some((first, rest)) = self.0.split_first() else { return Ok(0) };
        b[0] = *first;
        self.0 = rest;
        Ok(1)
    }
}

/// A frame that comes one byte at a time is cut whole once its last byte is there, and two frames in one read come
/// out as two; this is the one reader the file view's line uses too.
#[test]
fn frames_are_cut_whole_however_the_bytes_come() {
    let a = encode(&ToDesk::Look(sample::look("a")));
    let b = encode(&ToDesk::Hello { version: VERSION, window: s("x") });
    let mut f = Frames::default();
    let mut d = Drip(&a);
    let mut got = None;
    for _ in 0..a.len() {
        assert!(f.fill(&mut d).unwrap());
        if let Some(x) = f.next_body() {
            got = Some(x.unwrap());
        }
    }
    assert_eq!(got.as_deref(), Some(&a[4..]));
    assert_eq!(f.unread(), 0);
    let both: Vec<u8> = a.iter().chain(&b).copied().collect();
    let mut f = Frames::default();
    assert!(f.fill(&mut &both[..]).unwrap(), "a short read ends the fill (a blocking reader never waits twice)");
    assert!(f.has_whole());
    assert_eq!(f.next_body().unwrap().unwrap(), &a[4..]);
    assert_eq!(f.next_body().unwrap().unwrap(), &b[4..]);
    assert!(f.next_body().is_none() && !f.has_whole());
    // Half a frame stays unread: a peer that ends now ended in the middle of a message.
    let mut f = Frames::default();
    f.fill(&mut &a[..a.len() / 2]).unwrap();
    assert!(f.next_body().is_none());
    assert_eq!(f.unread(), a.len() / 2);
    assert_eq!(frame(b"xyz"), [3, 0, 0, 0, b'x', b'y', b'z']);
}

/// A length over 16 MiB is refused from its four bytes alone (nothing of the body is waited for) and the buffer is
/// emptied; 16 MiB itself is a length that waits for its body.
#[test]
fn a_frame_over_16_mib_is_refused_before_its_body() {
    let mut f = Frames::default();
    let mut head = ((MAX_FRAME + 1) as u32).to_le_bytes().to_vec();
    head.extend_from_slice(b"{\"hello\"");
    f.fill(&mut &head[..]).unwrap();
    assert!(f.has_whole());
    assert_eq!(f.next_body(), Some(Err(format!("a frame of {} bytes", MAX_FRAME + 1))));
    assert_eq!(f.unread(), 0);
    let mut f = Frames::default();
    f.fill(&mut &(MAX_FRAME as u32).to_le_bytes()[..]).unwrap();
    assert!(f.next_body().is_none() && !f.has_whole(), "16 MiB is allowed: it waits");
}

/// The first message must be a hello of this version; another version, another first message, a second hello, a
/// broken or truncated body, trailing bytes, an unknown field or kind each end the line with a reason.
#[test]
fn hello_version_and_broken_messages_are_refused() {
    let mut l = Line::default();
    let e = l.take(&body(&ToDesk::Hello { version: VERSION + 1, window: s("x") })).unwrap_err();
    assert!(e.contains("version 2"), "{e}");
    let mut l = Line::default();
    assert_eq!(l.take(&body(&ToDesk::Look(sample::look("")))), Err(s("the first message is no hello")));
    let mut l = Line::default();
    hello(&mut l);
    assert_eq!(l.take(&body(&ToDesk::Hello { version: VERSION, window: s("x") })), Err(s("a second hello")));
    let good = body(&ToDesk::Look(sample::look("")));
    let mut trailing = good.clone();
    trailing.extend_from_slice(b" 1");
    for bad in [&good[..good.len() - 1], &trailing[..], b"", b"\xff\xfe", br#"{"look":{"root":{"blink":{"id":"x"}}}}"#, br#"{"hello":{"version":1,"window":"x","extra":1}}"#, br#"{"look":{"root":{"text":{"id":"t","text":"x","colour":"red"}}}}"#] {
        let e = l.take(bad).unwrap_err();
        assert!(e.starts_with("a broken message"), "{e} for {}", String::from_utf8_lossy(bad));
    }
    assert_eq!(l.look(), None, "nothing broken was kept");
}

/// A patch replaces exactly the part it names; one for an id the look does not have, one before any look, and a
/// look with an id twice are refused.
#[test]
fn patches_change_one_part_and_unknown_ids_are_refused() {
    let mut l = Line::default();
    hello(&mut l);
    assert_eq!(l.take(&body(&ToDesk::Patch(Node::Heading { id: s("title"), text: s("x") }))), Err(s("a patch before the first look")));
    l.take(&body(&ToDesk::Look(sample::look("")))).unwrap();
    let new = Node::Badge { id: s("state"), text: s("geändert"), role: Role::Accent };
    assert_eq!(l.take(&body(&ToDesk::Patch(new.clone()))), Ok(Change::Patch(s("state"))));
    let mut want = sample::look("");
    want.root.replace(new).unwrap();
    assert_eq!(l.look(), Some(&want), "only the named part changed");
    let e = l.take(&body(&ToDesk::Patch(Node::Heading { id: s("nirgends"), text: s("x") }))).unwrap_err();
    assert_eq!(e, "a patch for part nirgends, which the look does not have");
    // A patch that would give an id twice.
    let mut l = Line::default();
    hello(&mut l);
    l.take(&body(&ToDesk::Look(sample::look("")))).unwrap();
    let twice = Node::Column { id: s("echo"), children: vec![Node::Text { id: s("title"), text: s("x"), role: Role::Plain }] };
    assert_eq!(l.take(&body(&ToDesk::Patch(twice))), Err(s("the id title is given twice")));
    let dup = Look { root: Node::Column { id: s("a"), children: vec![Node::Heading { id: s("a"), text: s("x") }] } };
    assert_eq!(check::check(&dup), Err(s("the id a is given twice")));
}

fn column(children: Vec<Node>) -> Look {
    Look { root: Node::Column { id: s("root"), children } }
}

fn text(id: &str, t: &str) -> Node {
    Node::Text { id: s(id), text: s(t), role: Role::Plain }
}

/// Every limit holds: depth, parts, rows, text length, control characters, ids, choices, progress, pictures and
/// their size and path, one confirm dialog; a nesting deeper than JSON's own limit is a broken message, not a crash.
#[test]
fn hostile_looks_are_refused_with_a_reason() {
    let mut deep = text("leaf", "x");
    for i in 0..MAX_DEPTH {
        deep = Node::Column { id: format!("c{i}"), children: vec![deep] };
    }
    assert!(check::check(&Look { root: deep.clone() }).unwrap_err().contains("nested 25 deep"));
    let many = column((0..MAX_PARTS).map(|i| text(&format!("t{i}"), "x")).collect());
    assert_eq!(check::check(&many), Err(format!("the look has more than {MAX_PARTS} parts")));
    let rows = |n: usize| Node::List { id: s("l"), rows: vec![ListRow { text: s("r"), ..Default::default() }; n], selected: None };
    check::check(&column(vec![rows(MAX_ROWS)])).unwrap();
    assert_eq!(check::check(&column(vec![rows(MAX_ROWS + 1)])), Err(format!("the look has more than {MAX_ROWS} list rows")));
    let long = "x".repeat(MAX_TEXT + 1);
    for (bad, why) in [
        (column(vec![text("t", &long)]), "4097 bytes long"),
        (column(vec![text("t", "a\u{1b}[2J")]), "control character"),
        (column(vec![text("t ", "x")]), "is no part id"),
        (column(vec![text(&"i".repeat(65), "x")]), "is no part id"),
        (column(vec![Node::Tabs { id: s("t"), tabs: vec![s("a")], chosen: 1 }]), "chooses items 1 of 1"),
        (column(vec![Node::Side { id: s("t"), items: vec![s("a"); 65], chosen: 0, children: vec![] }]), "65 items"),
        (column(vec![Node::Progress { id: s("p"), permille: 1001, label: s("") }]), "1001 of 1000"),
        (column(vec![Node::List { id: s("l"), rows: vec![], selected: Some(0) }]), "selects row 0 of 0"),
        (column(vec![Node::Image { id: s("i"), source: Source::File(s("../ctxd/x.png")), alt: s("") }]), "no path inside"),
        (column(vec![Node::Image { id: s("i"), source: Source::File(s("/etc/passwd")), alt: s("") }]), "no path inside"),
        (column(vec![Node::Image { id: s("i"), source: Source::Bytes(bitsact::base64::encode(&vec![0; check::MAX_IMAGE + 1])), alt: s("") }]), "larger than 4 MiB"),
        (column(vec![Node::Image { id: s("i"), source: Source::Bytes(s("!!")), alt: s("") }]), "not base64"),
        (column((0..2).map(|i| Node::Confirm { id: format!("c{i}"), title: s("?"), lines: vec![], ok: s("Ja") }).collect()), "more than one confirm"),
        (column((0..33).map(|i| Node::Image { id: format!("i{i}"), source: Source::File(s("a.png")), alt: s("") }).collect()), "more than 32 pictures"),
        (column(vec![Node::Confirm { id: s("c"), title: s("?"), lines: vec![s("x"); 17], ok: s("Ja") }]), "has 17 lines"),
    ] {
        let e = check::check(&bad).unwrap_err();
        assert!(e.contains(why), "{e} (want {why})");
    }
    check::check(&column(vec![Node::Image { id: s("i"), source: Source::Bytes(bitsact::base64::encode(&vec![0; check::MAX_IMAGE])), alt: s("") }])).unwrap();
    check::check(&column(vec![Node::Confirm { id: s("c"), title: s("?"), lines: vec![s("x"); 16], ok: s("Ja") }])).unwrap();
    // JSON nested past serde_json's recursion limit: refused as broken, the stack holds.
    let mut nested = String::new();
    for i in 0..200 {
        nested.push_str(&format!(r#"{{"column":{{"id":"c{i}","children":["#));
    }
    let mut l = Line::default();
    hello(&mut l);
    let e = l.take(format!(r#"{{"look":{{"root":{nested}"#).as_bytes()).unwrap_err();
    assert!(e.starts_with("a broken message"), "{e}");
}

/// A look of 100 000 list rows (the most a look may hold) is taken whole; the time its parse and check take on this
/// host is printed for the spec (FP-1's spec, section 2.1, names it), not judged.
#[test]
fn a_look_of_the_most_rows_is_taken() {
    let rows = (0..MAX_ROWS).map(|i| ListRow { text: format!("Notiz {i}"), detail: s("eine zweite Zeile"), badge: String::new() }).collect();
    let b = body(&ToDesk::Look(column(vec![Node::List { id: s("l"), rows, selected: Some(99_999) }])));
    assert!(b.len() < MAX_FRAME, "{} bytes", b.len());
    let mut l = Line::default();
    hello(&mut l);
    let t = std::time::Instant::now();
    assert_eq!(l.take(&b), Ok(Change::Look));
    eprintln!("progwin: a look of {MAX_ROWS} rows ({} KiB) parsed and checked in {} ms", b.len() >> 10, t.elapsed().as_millis());
}

/// The client half against a stand-in for bitscomp's end: hello both ways, a look and a patch arrive as sent and
/// pass the same rules, an event comes back, and bitscomp's goodbye is the client's error with its reason.
#[test]
fn the_client_speaks_the_line() {
    let (mine, mut desk) = UnixStream::pair().unwrap();
    let end = std::thread::spawn(move || {
        let mut f = Frames::default();
        let mut line = Line::default();
        let mut changes = Vec::new();
        while changes.len() < 3 {
            while let Some(b) = f.next_body() {
                changes.push(line.take(&b.unwrap()).unwrap());
                if changes.len() == 1 {
                    desk.write_all(&encode(&ToProg::Hello { version: VERSION })).unwrap();
                }
            }
            if changes.len() < 3 {
                assert!(f.fill(&mut desk).unwrap());
            }
        }
        desk.write_all(&encode(&ToProg::Event(Event::Pressed { id: s("add") }))).unwrap();
        desk.write_all(&encode(&ToProg::Bye { why: s("das Fenster ist zu") })).unwrap();
        (changes, line.look().cloned())
    });
    let mut c = crate::Client::over(mine, "notizen").unwrap();
    c.look(&sample::look("")).unwrap();
    let badge = Node::Badge { id: s("state"), text: s("neu"), role: Role::Plain };
    assert_eq!(c.patch(&Node::Heading { id: s("nirgends"), text: s("x") }), Err(s("the look has no part nirgends")), "refused before it goes");
    c.patch(&badge).unwrap();
    assert_eq!(c.next(), Ok(Event::Pressed { id: s("add") }));
    assert_eq!(c.next(), Err(s("das Fenster ist zu")));
    let (changes, look) = end.join().unwrap();
    assert_eq!(changes, [Change::Hello(s("notizen")), Change::Look, Change::Patch(s("state"))]);
    let mut want = sample::look("");
    want.root.replace(badge).unwrap();
    assert_eq!(look, Some(want));
    // A refusal before the hello: the client says bitscomp's reason.
    let (mine, mut desk) = UnixStream::pair().unwrap();
    desk.write_all(&encode(&ToProg::Bye { why: s("kein Programm der Bibliothek") })).unwrap();
    assert_eq!(crate::Client::over(mine, "x").err(), Some(s("kein Programm der Bibliothek")));
    let (mine, mut desk) = UnixStream::pair().unwrap();
    desk.write_all(&encode(&ToProg::Hello { version: VERSION + 1 })).unwrap();
    assert_eq!(crate::Client::over(mine, "x").err(), Some(format!("bitscomp speaks version {}, this program {VERSION}", VERSION + 1)));
    let mut buf = [0u8; 4];
    desk.read_exact(&mut buf).unwrap();
}

/// A blocking client whose next event filled its read exactly (64 KiB) gets it at once: the reader stops when a
/// whole frame is there instead of reading again and waiting for bytes that never come.
#[test]
fn an_event_of_exactly_one_read_is_not_waited_past() {
    let (mine, mut desk) = UnixStream::pair().unwrap();
    desk.write_all(&encode(&ToProg::Hello { version: VERSION })).unwrap();
    let mut c = crate::Client::over(mine, "notizen").unwrap();
    let empty = encode(&ToProg::Event(Event::FieldChanged { id: s("f"), text: String::new() })).len();
    let e = Event::FieldChanged { id: s("f"), text: "x".repeat(64 * 1024 - empty) };
    let f = encode(&ToProg::Event(e.clone()));
    assert_eq!(f.len(), 64 * 1024);
    desk.write_all(&f).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(c.next()));
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(10)), Ok(Ok(e)), "the event came without another read");
    drop(desk);
}

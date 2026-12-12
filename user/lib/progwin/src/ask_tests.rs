//! A question to the AI over the line: the client sends its pictures and the question as frames of their own and
//! waits for the one answer, keeping the window's events for later; a service's line asks and opens no window; every
//! outcome crosses with its code.

use std::io::Write;
use std::os::unix::net::UnixStream;

use serde_json::json;

use crate::frame::{Frames, MAX_FRAME};
use crate::line::{Change, Line};
use crate::msg::{Event, Outcome, ToDesk, ToProg, VERSION, decode, encode};

fn s(t: &str) -> String {
    t.to_string()
}

fn body<T: serde::Serialize>(m: &T) -> Vec<u8> {
    encode(m)[4..].to_vec()
}

/// What bitscomp's end reads until `n` changes came, answering the hello.
fn desk_reads(desk: &mut UnixStream, f: &mut Frames, line: &mut Line, n: usize) -> Vec<Change> {
    let mut changes = Vec::new();
    while changes.len() < n {
        while let Some(b) = f.next_body() {
            let c = line.take(&b.unwrap()).unwrap();
            if matches!(c, Change::Hello(_) | Change::Serve(_)) {
                desk.write_all(&encode(&ToProg::Hello { version: VERSION })).unwrap();
            }
            changes.push(c);
        }
        if changes.len() < n {
            assert!(f.fill(desk).unwrap());
        }
    }
    changes
}

/// The pictures go first, each in a frame of its own (eight of 7.5 MB do not fit one frame), then the question; the
/// client waits for the answer with its id, and an event that comes meanwhile is the next `next`. Without the
/// question in the line, a program could not ask the AI at all.
#[test]
fn a_question_goes_as_pictures_then_words_and_waits_for_its_answer() {
    let (mine, mut desk) = UnixStream::pair().unwrap();
    let big = vec![7u8; 7_500_000];
    let end = std::thread::spawn(move || {
        let (mut f, mut line) = (Frames::default(), Line::default());
        let changes = desk_reads(&mut desk, &mut f, &mut line, 4);
        desk.write_all(&encode(&ToProg::Event(Event::Pressed { id: s("add") }))).unwrap();
        desk.write_all(&encode(&ToProg::Answer { id: 1, outcome: Outcome::Fits(json!({"titel": "Faust"})) })).unwrap();
        changes
    });
    let mut c = crate::Client::over(mine, "notizen").unwrap();
    let schema = json!({"type": "object", "properties": {"titel": {"type": "string"}}});
    assert_eq!(c.ask(&schema, &[b"\x89PNG", &big], "Was steht da?"), Ok(Outcome::Fits(json!({"titel": "Faust"}))));
    assert!(c.ready(), "the event that came meanwhile waits");
    assert_eq!(c.next(), Ok(Event::Pressed { id: s("add") }));
    let changes = end.join().unwrap();
    assert_eq!(changes[0], Change::Hello(s("notizen")));
    assert_eq!(changes[1], Change::Picture { id: 1, data: bitsact::base64::encode(b"\x89PNG") });
    assert!(matches!(&changes[2], Change::Picture { id: 1, data } if bitsact::base64::decode(data).unwrap() == vec![7u8; 7_500_000]));
    assert_eq!(changes[3], Change::Ask { id: 1, schema, text: s("Was steht da?") });
}

/// A picture too big for any frame stops the question before a frame of it goes (none of its pictures is left at
/// bitscomp's end), and bitscomp's goodbye while the client waits is its error.
#[test]
fn a_question_goes_whole_or_not_at_all() {
    let (mine, mut desk) = UnixStream::pair().unwrap();
    desk.write_all(&encode(&ToProg::Hello { version: VERSION })).unwrap();
    let mut c = crate::Client::serving(mine, "notizen").unwrap();
    let huge = vec![0u8; MAX_FRAME];
    let e = c.ask(&json!({}), &[b"\xff\xd8\xff", &huge], "?").unwrap_err();
    assert!(e.contains("bytes long"), "{e}");
    let mut f = Frames::default();
    desk.set_nonblocking(true).unwrap();
    assert!(f.fill(&mut desk).unwrap());
    let hello: ToDesk = decode(&f.next_body().unwrap().unwrap()).unwrap();
    assert_eq!(hello, ToDesk::Serve { version: VERSION, window: s("notizen") });
    assert!(f.next_body().is_none(), "nothing of the question went");
    desk.write_all(&encode(&ToProg::Bye { why: s("es schickte etwas, das ein Programmfenster nicht annimmt") })).unwrap();
    assert_eq!(c.ask(&json!({}), &[], "?"), Err(s("es schickte etwas, das ein Programmfenster nicht annimmt")));
}

/// A service's line only asks: a look or a patch on it breaks the line's rules, a question does not. Without the
/// rule a service could open a window nobody started.
#[test]
fn a_services_line_asks_and_opens_no_window() {
    let mut l = Line::default();
    assert_eq!(l.take(&body(&ToDesk::Serve { version: VERSION, window: s("notizen") })), Ok(Change::Serve(s("notizen"))));
    assert_eq!(l.take(&body(&ToDesk::Ask { id: 3, schema: json!({}), text: s("?") })), Ok(Change::Ask { id: 3, schema: json!({}), text: s("?") }));
    assert_eq!(l.take(&body(&ToDesk::Look(crate::sample::look("")))), Err(s("a service's line has no window to show a look in")));
    assert_eq!(l.take(&body(&ToDesk::Hello { version: VERSION, window: s("notizen") })), Err(s("a second hello")));
    let mut early = Line::default();
    assert_eq!(early.take(&body(&ToDesk::Picture { id: 1, data: s("iVBO") })), Err(s("the first message is no hello")));
    assert_eq!(early.take(&body(&ToDesk::Serve { version: VERSION + 1, window: s("x") })), Err(format!("the program speaks version {}, bitscomp {VERSION}", VERSION + 1)));
}

/// Every outcome crosses as itself, and each sentence's exit code of assist --once is its outcome; a code assist
/// does not end with is none.
#[test]
fn every_outcome_keeps_its_exit_code() {
    let all = [Outcome::Fits(json!([1, 2])), Outcome::NoAnswer(s("a")), Outcome::WrongCall(s("b")), Outcome::Cut(s("c")), Outcome::Unfit(s("d"))];
    for (code, o) in all.into_iter().enumerate() {
        if let Outcome::NoAnswer(w) | Outcome::WrongCall(w) | Outcome::Cut(w) | Outcome::Unfit(w) = &o {
            assert_eq!(Outcome::of_code(code as i64, w.clone()).as_ref(), Some(&o));
        }
        let m = ToProg::Answer { id: 9, outcome: o };
        assert_eq!(decode::<ToProg>(&body(&m)), Ok(m));
    }
    assert_eq!(Outcome::of_code(0, s("x")), None, "a fitting answer is a value, not a sentence");
    assert_eq!(Outcome::of_code(5, s("x")), None);
}

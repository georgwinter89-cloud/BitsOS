//! A program's question to the AI over its line (Georg 08.12.2026, "Weg 1"): the pictures and the question go on to
//! `assist serve` with the program's name from the library and the answer comes back to the program; its service asks
//! without a window; a peer the judge refuses asks nothing; a program that goes away stops its question; a connection
//! to the assistant that ends answers what was asked on it.

use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;

use mcpreg::Json;
use progwin::msg::encode;
use progwin::{Outcome, ToDesk, ToProg};
use serde_json::json;
use smithay::reexports::calloop::EventLoop;

use crate::assist_client::Msg;
use crate::assist_fake::{self, Fake};
use crate::pwin::ask::AWAY;
use crate::pwin::entry_tests::{file_of, index, label};
use crate::pwin::link::RULE;
use crate::pwin::tests::{feed, feed_to_end, line, read_prog};
use crate::state::App;

fn send(theirs: &mut UnixStream, m: &ToDesk) {
    theirs.write_all(&encode(m)).unwrap();
}

fn service_hello(theirs: &mut UnixStream) {
    send(theirs, &ToDesk::Serve { version: progwin::VERSION, window: crate::pwin::tests::WINDOW.into() });
}

/// The program's requests the assistant got (pictures and questions, in their order).
fn requests(f: &mut Fake, a: &mut App) -> Vec<Json> {
    f.pump(a);
    let mut all: Vec<Json> = ["program_picture", "program", "program_cancel"].iter().flat_map(|op| f.got(a, op)).collect();
    all.sort_by_key(|j| (j.get("id").and_then(Json::as_u64), j.get("op").and_then(Json::as_str) != Some("program_picture")));
    all
}

fn assistant_says(a: &mut App, line: serde_json::Value) {
    a.assist_msg(Msg::Line(Json::parse(&line.to_string()).unwrap()));
}

/// A window's program asks: its picture and its question go to the assistant under a number of bitscomp's, named
/// with the library entry's name (never a word of the program's), the answer comes back under the program's id, and
/// the window's events are not mixed up with it. Without the relay a program had no way to the AI.
#[test]
fn a_question_goes_on_with_the_librarys_name_and_its_answer_comes_back() {
    let (_d, mut a, mut f) = assist_fake::app();
    let (no, mut r, mut theirs) = line(&mut a);
    send(&mut theirs, &ToDesk::Hello { version: progwin::VERSION, window: crate::pwin::tests::WINDOW.into() });
    send(&mut theirs, &ToDesk::Picture { id: 5, data: "iVBORw0KGgo=".into() });
    send(&mut theirs, &ToDesk::Ask { id: 5, schema: json!({"type": "object"}), text: "Was steht da?".into() });
    assert!(feed(&mut a, no, &mut r).0);
    assert_eq!(read_prog(&mut theirs), ToProg::Hello { version: progwin::VERSION });
    let got = requests(&mut f, &mut a);
    assert_eq!(got.len(), 2, "{got:?}");
    let n = got[0].get("id").and_then(Json::as_u64).unwrap();
    assert_eq!((got[0].get("op").and_then(Json::as_str), got[0].get("data").and_then(Json::as_str)), (Some("program_picture"), Some("iVBORw0KGgo=")));
    assert_eq!(got[1].get("id").and_then(Json::as_u64), Some(n), "the picture goes with its question");
    assert_eq!(got[1].get("program").and_then(Json::as_str), Some("Probe"), "the library's name, not the window id the program said");
    assert_eq!(got[1].get("text").and_then(Json::as_str), Some("Was steht da?"));
    assert_eq!(got[1].get("schema").map(ToString::to_string), Some(r#"{"type":"object"}"#.into()));
    assistant_says(&mut a, json!({"op": "program", "id": n, "code": 0, "value": {"titel": "Faust"}}));
    assert_eq!(read_prog(&mut theirs), ToProg::Answer { id: 5, outcome: Outcome::Fits(json!({"titel": "Faust"})) });
    // The next question of the line, ended with a sentence: its code and words cross as they are.
    send(&mut theirs, &ToDesk::Ask { id: 6, schema: json!({}), text: "Noch eine?".into() });
    assert!(feed(&mut a, no, &mut r).0);
    let n = requests(&mut f, &mut a)[0].get("id").and_then(Json::as_u64).unwrap();
    assistant_says(&mut a, json!({"op": "program", "id": n, "code": 3, "message": "Der Anbieter hat die Antwort abgelehnt."}));
    assert_eq!(read_prog(&mut theirs), ToProg::Answer { id: 6, outcome: Outcome::Cut("Der Anbieter hat die Antwort abgelehnt.".into()) });
    // A question asked twice while it is open breaks the line's rules.
    send(&mut theirs, &ToDesk::Ask { id: 7, schema: json!({}), text: "a".into() });
    send(&mut theirs, &ToDesk::Ask { id: 7, schema: json!({}), text: "b".into() });
    feed_to_end(&mut a, no, &mut r);
    assert!(matches!(read_prog(&mut theirs), ToProg::Bye { why } if why.contains("asked already")));
}

/// A picture of a question that was asked already breaks the line's rules, and nothing of it reaches the assistant.
/// Without the rule the picture would go to the assistant after its question, which then ran without it.
#[test]
fn a_picture_after_its_question_ends_the_line() {
    let (_d, mut a, mut f) = assist_fake::app();
    let (no, mut r, mut theirs) = line(&mut a);
    service_hello(&mut theirs);
    send(&mut theirs, &ToDesk::Ask { id: 8, schema: json!({}), text: "Was?".into() });
    send(&mut theirs, &ToDesk::Picture { id: 8, data: "iVBORw0KGgo=".into() });
    feed_to_end(&mut a, no, &mut r);
    assert_eq!(read_prog(&mut theirs), ToProg::Hello { version: progwin::VERSION });
    assert!(matches!(read_prog(&mut theirs), ToProg::Bye { why } if why.contains("asked already")));
    let got = requests(&mut f, &mut a);
    let ops: Vec<_> = got.iter().filter_map(|j| j.get("op").and_then(Json::as_str)).collect();
    assert_eq!(ops, ["program", "program_cancel"], "no picture after the question: {got:?}");
}

/// A line asks one question at a time: a picture of a second id before the first question's answer breaks the
/// line's rules, so pictures under ever new ids cannot pile up as questions bitscomp and the assistant keep. After
/// the answer the next id is welcome. Without the rule every id was one more entry, each looked up by every frame.
#[test]
fn a_line_asks_one_question_at_a_time() {
    let (_d, mut a, mut f) = assist_fake::app();
    let (no, mut r, mut theirs) = line(&mut a);
    service_hello(&mut theirs);
    send(&mut theirs, &ToDesk::Ask { id: 1, schema: json!({}), text: "Eins?".into() });
    assert!(feed(&mut a, no, &mut r).0);
    assert_eq!(read_prog(&mut theirs), ToProg::Hello { version: progwin::VERSION });
    let n = requests(&mut f, &mut a)[0].get("id").and_then(Json::as_u64).unwrap();
    assistant_says(&mut a, json!({"op": "program", "id": n, "code": 0, "value": 1}));
    assert_eq!(read_prog(&mut theirs), ToProg::Answer { id: 1, outcome: Outcome::Fits(json!(1)) });
    // One write: a socket takes many small frames only as one piece.
    let many: Vec<u8> = (2..1000).flat_map(|id| encode(&ToDesk::Picture { id, data: String::new() })).collect();
    theirs.write_all(&many).unwrap();
    feed_to_end(&mut a, no, &mut r);
    assert!(matches!(read_prog(&mut theirs), ToProg::Bye { why } if why == "question 3 while question 2 waits for its answer"));
    let got = requests(&mut f, &mut a);
    let ops: Vec<_> = got.iter().filter_map(|j| Some((j.get("op")?.as_str()?, j.get("id")?.as_u64()?))).collect();
    assert_eq!(ops, [("program_picture", n + 1), ("program_cancel", n + 1)], "the first new id went on, the second ended the line");
}

/// While the requests waiting for the assistant are past assist_client's BACKLOG, a program's line is not read on: a
/// third picture of a frame's size waits in the line until the assistant took the first two, then goes on. Without
/// the hold bitscomp queued every picture a program wrote, as fast as it wrote them, whatever the assistant took.
#[test]
fn a_line_waits_while_the_assistant_has_more_than_its_backlog_to_take() {
    let (_d, mut a, mut f) = assist_fake::app();
    let (no, mut r, mut theirs) = line(&mut a);
    service_hello(&mut theirs);
    assert!(feed(&mut a, no, &mut r).0);
    assert_eq!(read_prog(&mut theirs), ToProg::Hello { version: progwin::VERSION });
    // Each read waits for the program's bytes (at most a while), so the loop below follows its writing.
    r.set_nonblocking(false).unwrap();
    r.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    let big = "A".repeat(crate::assist_client::BACKLOG / 2 + 1);
    let writer = std::thread::spawn(move || {
        for _ in 0..3 {
            send(&mut theirs, &ToDesk::Picture { id: 1, data: big.clone() });
        }
        theirs
    });
    // Read as calloop would while the socket has bytes, until the line holds (or all three went on).
    for _ in 0..100_000 {
        assert!(feed(&mut a, no, &mut r).0);
        if a.pwin.link(no).is_some_and(|l| l.held) || f.queued() == 3 {
            break;
        }
    }
    assert!(a.pwin.link(no).is_some_and(|l| l.held), "the line holds");
    assert!(a.assist_client.as_ref().unwrap().backlog.over(), "two pictures wait for the assistant");
    let _theirs = writer.join().unwrap();
    for _ in 0..10 {
        assert!(feed(&mut a, no, &mut r).0, "a held line stays open");
    }
    assert_eq!(f.queued(), 2, "the third picture is not queued while the first two wait");
    // The assistant takes what waits: the held line goes on with its third picture.
    let got = requests(&mut f, &mut a);
    assert_eq!(got.len(), 3, "the third went on once the first two were taken");
    assert!(got.iter().all(|j| j.get("op").and_then(Json::as_str) == Some("program_picture")));
    assert!(a.pwin.link(no).is_some_and(|l| !l.held), "the line is read again");
}

/// A program's service says its hello as the service of its window: no window opens, its question goes on as the
/// window's would, and a look on its line breaks the rules. Without the service's hello a program could ask only
/// while its window is open.
#[test]
fn the_service_asks_without_a_window() {
    let (_d, mut a, mut f) = assist_fake::app();
    let (no, mut r, mut theirs) = line(&mut a);
    service_hello(&mut theirs);
    send(&mut theirs, &ToDesk::Ask { id: 1, schema: json!({}), text: "Wochenplan?".into() });
    let (open, argv) = feed(&mut a, no, &mut r);
    assert!(open && argv.is_none(), "no window opens");
    assert_eq!(read_prog(&mut theirs), ToProg::Hello { version: progwin::VERSION });
    let got = requests(&mut f, &mut a);
    assert_eq!(got[0].get("program").and_then(Json::as_str), Some("Probe"));
    assert!(a.pwin.link(no).is_some_and(|l| l.shown.is_none()));
    send(&mut theirs, &ToDesk::Look(crate::pwin::tests::plain_look()));
    feed_to_end(&mut a, no, &mut r);
    assert!(matches!(read_prog(&mut theirs), ToProg::Bye { why } if why.contains("has no window to show a look in")));
    let notice = a.desk.notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert_eq!(notice, format!("„Probe“ wurde geschlossen: {RULE}."), "Georg reads the library's name");
    // Its question stops with its line: the assistant is told.
    assert_eq!(requests(&mut f, &mut a).iter().filter(|j| j.get("op").and_then(Json::as_str) == Some("program_cancel")).count(), 1);
}

/// The judge's verdict on a program in an installed package's own view decides: the package's program asks with its
/// entry's name; a program no `.desktop` file names, one started by MCP's run and a peer of another uid get the
/// reason and nothing they sent reaches the assistant.
#[test]
fn only_a_judged_program_asks() {
    let (_d, mut a, mut f) = assist_fake::app();
    let ev: EventLoop<App> = EventLoop::try_new().unwrap();
    let (root, ix) = index("pwin-ask-judge");
    let demo = root.join("bin/progwin-demo");
    let pkg = file_of(&root.join("apps/notizbuch/1/root/usr/bin/notizbuch"));
    let at = |p: &str| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    let refused = [
        (Some((99, 1000)), label(7, false, file_of(&demo), ""), "which no .desktop file"),
        (Some((99, 1000)), label(usys::label::MCP_PROGRAM, false, pkg, ""), "MCP's run"),
        (Some((99, 1001)), label(1042, false, pkg, ""), "uid"),
    ];
    for (cred, l, why) in refused {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        service_hello(&mut theirs);
        send(&mut theirs, &ToDesk::Ask { id: 1, schema: json!({}), text: "Darf ich?".into() });
        let verdict = crate::pwin::judge::judge(cred, 1000, Some(&l), at, &ix);
        assert!(a.pwin_link(&ev.handle(), ours, verdict).is_none(), "{why}");
        assert!(matches!(read_prog(&mut theirs), ToProg::Bye { why: w } if w.contains(why)), "{why}");
    }
    assert!(requests(&mut f, &mut a).is_empty(), "nothing reached the assistant");
    let judged = crate::pwin::judge::judge(Some((98, 1000)), 1000, Some(&label(1042, false, pkg, "")), at, &ix).unwrap();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    ours.set_nonblocking(true).unwrap();
    let mut r = ours.try_clone().unwrap();
    let no = a.pwin_add(ours, judged);
    send(&mut theirs, &ToDesk::Serve { version: progwin::VERSION, window: "notizbuch".into() });
    send(&mut theirs, &ToDesk::Ask { id: 1, schema: json!({}), text: "Darf ich?".into() });
    assert!(feed(&mut a, no, &mut r).0);
    let got = requests(&mut f, &mut a);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].get("program").and_then(Json::as_str), Some("Notizbuch"), "the package's entry names it");
}

/// A connection to the assistant that ends answers the question asked on it (no answer comes on a new one), and a
/// question whose pictures went on the old one is answered too, never asked without them. Without it the program
/// would wait for ever. (Two lines, the service's and the window's: a line asks one question at a time.)
#[test]
fn a_lost_assistant_answers_what_was_asked_on_it() {
    let (_d, mut a, mut f) = assist_fake::app();
    let (no, mut r, mut theirs) = line(&mut a);
    let (no2, mut r2, mut theirs2) = line(&mut a);
    service_hello(&mut theirs);
    send(&mut theirs2, &ToDesk::Hello { version: progwin::VERSION, window: crate::pwin::tests::WINDOW.into() });
    send(&mut theirs, &ToDesk::Ask { id: 1, schema: json!({}), text: "Eins?".into() });
    send(&mut theirs2, &ToDesk::Picture { id: 2, data: "iVBORw0KGgo=".into() });
    assert!(feed(&mut a, no, &mut r).0);
    assert!(feed(&mut a, no2, &mut r2).0);
    assert_eq!(read_prog(&mut theirs), ToProg::Hello { version: progwin::VERSION });
    assert_eq!(read_prog(&mut theirs2), ToProg::Hello { version: progwin::VERSION });
    a.assist_msg(Msg::Down("the assistant closed the connection".into()));
    assert_eq!(read_prog(&mut theirs), ToProg::Answer { id: 1, outcome: Outcome::NoAnswer(AWAY.into()) });
    a.assist_msg(Msg::Up);
    f.pump(&mut a);
    send(&mut theirs2, &ToDesk::Ask { id: 2, schema: json!({}), text: "Zwei?".into() });
    assert!(feed(&mut a, no2, &mut r2).0);
    assert_eq!(read_prog(&mut theirs2), ToProg::Answer { id: 2, outcome: Outcome::NoAnswer(AWAY.into()) });
    assert_eq!(requests(&mut f, &mut a).iter().filter(|j| j.get("op").and_then(Json::as_str) == Some("program")).count(), 1, "only the first question went, on the old connection");
}

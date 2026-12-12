//! The Request objects end to end on the host: Close by its owner and by anyone else, a caller that leaves the
//! bus, two requests at once, the order of reply and Response, a dialog that is not there, and Chromium's own
//! order of calls (the client program portald-client replays it).

mod common;
use common::*;
use futures_util::StreamExt;
use std::process::Command;
use std::time::Duration;
use zbus::message::Type;
use zbus::{Message, Variant};

fn token(t: &'static str) -> Opts<'static> {
    [("handle_token", Variant::from(t))].into_iter().collect()
}

/// Close by the request's owner ends the dialog (the fake sees its line close) and no Response follows.
#[test]
fn close_by_the_owner_ends_the_dialog_without_a_response() {
    let rig = Rig::new(&["hang"]);
    block(async {
        let c = rig.conn().await;
        let mut s = responses(&c).await;
        let h = ask(&c, "OpenFile", "", token("c1")).await.unwrap();
        let id = rig.fake.request()["id"].as_u64().unwrap();
        c.call_method(Some(NAME), h.as_str(), Some(REQ), "Close", &()).await.expect("Close by the owner");
        assert_eq!(rig.fake.next("the dialog's line closed"), format!("closed {id}"));
        assert!(response_within(&mut s, Duration::from_millis(500)).await.is_none(), "no Response after Close");
        let again = error_name(c.call_method(Some(NAME), h.as_str(), Some(REQ), "Close", &()).await);
        assert_eq!(again.as_deref(), Some("org.freedesktop.DBus.Error.UnknownObject"), "the Request object is gone");
    });
}

/// Another program may not close someone's request: AccessDenied with 1.20's words, and the dialog stays.
#[test]
fn close_by_another_program_is_refused() {
    let rig = Rig::new(&["hang"]);
    block(async {
        let (a, b) = (rig.conn().await, rig.conn().await);
        let h = ask(&a, "OpenFile", "", token("c2")).await.unwrap();
        let id = rig.fake.request()["id"].as_u64().unwrap();
        match b.call_method(Some(NAME), h.as_str(), Some(REQ), "Close", &()).await {
            Err(zbus::Error::FDO(e)) => assert_eq!(*e, zbus::fdo::Error::AccessDenied("Portal operation not allowed: Unmatched caller".into())),
            other => panic!("Close by another program: {other:?}"),
        }
        assert!(rig.fake.quiet(Duration::from_millis(300)).is_none(), "the dialog stays open");
        a.call_method(Some(NAME), h.as_str(), Some(REQ), "Close", &()).await.expect("the owner still may");
        assert_eq!(rig.fake.next("closed by the owner"), format!("closed {id}"));
    });
}

/// A program that leaves the bus takes its open requests with it: each dialog's line closes.
#[test]
fn a_caller_leaving_the_bus_closes_its_requests() {
    let rig = Rig::new(&["hang"]);
    block(async {
        let c = rig.conn().await;
        ask(&c, "OpenFile", "", token("l1")).await.unwrap();
        ask(&c, "SaveFile", "", token("l2")).await.unwrap();
        let ids = [rig.fake.request()["id"].as_u64().unwrap(), rig.fake.request()["id"].as_u64().unwrap()];
        drop(c);
        let mut closed = [rig.fake.next("a close"), rig.fake.next("the other close")];
        closed.sort();
        let mut want = ids.map(|i| format!("closed {i}"));
        want.sort();
        assert_eq!(closed, want);
    });
}

/// A second request while one is open reaches the dialog too; each is answered on its own, also from two programs.
#[test]
fn a_second_request_while_one_is_open() {
    let rig = Rig::new(&["hang", r#"json:{"response":0,"uris":["file:///second"]}"#, r#"json:{"response":0,"uris":["file:///third"]}"#]);
    block(async {
        let (a, b) = (rig.conn().await, rig.conn().await);
        let (mut sa, mut sb) = (responses(&a).await, responses(&b).await);
        let first = ask(&a, "OpenFile", "", token("same")).await.unwrap();
        let one = rig.fake.request()["id"].as_u64().unwrap();
        // The same token again while the first is open: a path of its own.
        let second = ask(&a, "OpenFile", "", token("same")).await.unwrap();
        assert!(second.starts_with(&format!("{first}/")), "{second} beside {first}");
        rig.fake.request();
        let (p, code, r) = response(&mut sa).await;
        assert_eq!((p, code, uris(&r)), (second, 0, vec!["file:///second".to_string()]));
        let third = ask(&b, "SaveFile", "", token("same")).await.unwrap();
        assert_ne!(third, first, "another program's request has its own sender part");
        rig.fake.request();
        let (p, code, r) = response(&mut sb).await;
        assert_eq!((p, code, uris(&r)), (third, 0, vec!["file:///third".to_string()]));
        assert!(response_within(&mut sa, Duration::from_millis(300)).await.is_none(), "the first one is still open");
        a.call_method(Some(NAME), first.as_str(), Some(REQ), "Close", &()).await.unwrap();
        assert_eq!(rig.fake.next("the first closed"), format!("closed {one}"));
    });
}

/// With a dialog that answers at once, the program gets the method's reply before the Response.
#[test]
fn the_reply_comes_before_the_response() {
    let rig = Rig::new(&[r#"json:{"response":0,"uris":["file:///fast"]}"#]);
    block(async {
        let c = rig.conn().await;
        let mut all = zbus::MessageStream::from(&c);
        let o: Opts = token("fast");
        let m = Message::method_call(PATH, "OpenFile").destination(NAME).interface(FC).build(&("", "T", o)).unwrap();
        let serial = m.primary_header().serial_num();
        // The Response is a unicast to this connection: no match rule is needed for it to arrive.
        c.send(&m).await.unwrap();
        let mut order = Vec::new();
        while order.len() < 2 {
            let m = all.next().await.unwrap().unwrap();
            let h = m.header();
            match m.message_type() {
                Type::MethodReturn if h.reply_serial() == Some(serial) => order.push("reply"),
                Type::Signal if h.member().is_some_and(|x| x == "Response") => order.push("response"),
                _ => {}
            }
        }
        assert_eq!(order, ["reply", "response"]);
    });
}

/// A dialog socket nobody listens on is response 2 at once, and the Request does not stay behind.
#[test]
fn no_dialog_is_response_two_and_nothing_stays() {
    let rig = Rig::new(&["hang"]);
    std::fs::remove_file(rig.dir.join("desk")).unwrap();
    block(async {
        let c = rig.conn().await;
        let mut s = responses(&c).await;
        let h = ask(&c, "OpenFile", "", token("none")).await.unwrap();
        let (p, code, _) = response(&mut s).await;
        assert_eq!((p.as_str(), code), (h.as_str(), 2));
        let again = error_name(c.call_method(Some(NAME), h.as_str(), Some(REQ), "Close", &()).await);
        assert_eq!(again.as_deref(), Some("org.freedesktop.DBus.Error.UnknownObject"));
    });
}

/// The parent window reaches the dialog as the program gave it, whatever its form.
#[test]
fn every_form_of_the_parent_window_is_passed_on() {
    let forms = ["", "wayland:QmFzZTY0aGFuZGxl", "x11:1a00003", "something else"];
    let rig = Rig::new(&[r#"json:{"response":1}"#]);
    block(async {
        let c = rig.conn().await;
        for f in forms {
            ask(&c, "OpenFile", f, Opts::new()).await.unwrap();
            assert_eq!(rig.fake.request()["parent_window"], f);
        }
    });
}

/// Chromium's order of calls (portald-client replays it) gets the version 4, the predicted handle and the Response.
#[test]
fn chromiums_order_of_calls_works() {
    let rig = Rig::new(&[r#"json:{"response":0,"uris":["file:///tmp/Bild%201.png"]}"#]);
    let out = Command::new(env!("CARGO_BIN_EXE_portald-client")).arg(rig.address()).args(["chromium", "wayland:h1"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}{}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines[0]["has_owner"], true);
    assert_eq!(lines[0]["version"], 4);
    assert_eq!(lines[0]["as_predicted"], true, "{}", lines[0]);
    assert_eq!(lines[1]["code"], 0);
    assert_eq!(lines[1]["results"]["uris"][0], "file:///tmp/Bild%201.png");
    let r = rig.fake.request();
    assert_eq!(r["options"]["multiple"], true);
    assert_eq!(r["options"]["modal"], true);
    assert_eq!(r["options"]["current_folder"], serde_json::json!(b"/tmp".to_vec()));
    assert_eq!(r["parent_window"], "wayland:h1");
}

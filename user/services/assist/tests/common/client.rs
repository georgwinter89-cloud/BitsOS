//! A client of `assist serve`'s socket for the serve tests: requests and their replies, the events kept apart.

use assist::json::{self, Json};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

pub struct Client {
    r: BufReader<UnixStream>,
    w: UnixStream,
    replies: VecDeque<Json>,
    events: VecDeque<Json>,
    /// Every line that ever came.
    pub all: String,
    /// How an event is kept (`tests/serve.rs` reads them as a view of before K1 did).
    view: fn(Json) -> Json,
}

impl Client {
    pub fn new(s: UnixStream, view: fn(Json) -> Json) -> Client {
        Client { r: BufReader::new(s.try_clone().unwrap()), w: s, replies: VecDeque::new(), events: VecDeque::new(), all: String::new(), view }
    }

    pub fn send(&mut self, line: &str) {
        writeln!(self.w, "{line}").unwrap();
    }

    fn read(&mut self) {
        let mut line = String::new();
        let n = self.r.read_line(&mut line).unwrap_or_else(|e| panic!("no line from the service: {e}\nso far:\n{}", self.all));
        assert!(n > 0 && line.ends_with('\n'), "the service closed the connection\nso far:\n{}", self.all);
        self.all.push_str(&line);
        let j = json::parse(line.trim()).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"));
        if j.get("ev").is_some() { self.events.push_back((self.view)(j)) } else { self.replies.push_back(j) }
    }

    /// The next answer to a request (events that come first are kept for `event`).
    pub fn reply(&mut self) -> Json {
        while self.replies.is_empty() {
            self.read();
        }
        self.replies.pop_front().unwrap()
    }

    pub fn ask(&mut self, line: &str) -> Json {
        self.send(line);
        self.reply()
    }

    pub fn event(&mut self) -> Json {
        while self.events.is_empty() {
            self.read();
        }
        self.events.pop_front().unwrap()
    }

    /// The events of question `id` up to the one that ends it.
    pub fn to_end(&mut self, id: i64) -> Vec<Json> {
        let mut out = Vec::new();
        loop {
            let e = self.event();
            assert_eq!(e.get("id").and_then(Json::as_i64), Some(id), "{}", e.to_text());
            let last = matches!(e.str("ev"), Some("done" | "error"));
            out.push(e);
            if last {
                return out;
            }
        }
    }
}

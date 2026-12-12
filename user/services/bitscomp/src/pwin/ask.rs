//! A program's question to the AI (Georg 08.12.2026, "Weg 1: eigener Zugang"): a program window's line, or its
//! service's (`X-BitsOS-Serve`, the same program judged the same way), carries the question, and bitscomp hands it on
//! to `assist serve` over the session's one connection (assist_client) with the program's name from the library,
//! never the program's own words. The program was judged before a byte of its line was read (judge.rs); assist serves
//! bitscomp alone, so no socket and no admission is new, and the key never leaves assist.
//!
//! bitscomp holds no question: each picture and each question goes on as it comes, and what waits is the assistant's,
//! bounded there by its memory budget; what waits on the way there is held at assist_client's `BACKLOG` (link.rs
//! reads no program line on while it is past). A line asks one question at a time (progwin's `Client::ask` waits
//! for its answer): a picture or question of another id before that answer breaks the line's rules, so what bitscomp
//! keeps is one entry per line at most, the line's id under a number of its own on the assistant's connection (two
//! lines may use the same id), and what the assistant holds and runs for programs is bounded by their lines. A line
//! that ends stops its question; a connection to the assistant that ends answers it (nothing comes back on a new
//! one).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use mcpreg::Json;
use progwin::{Outcome, ToProg};

use crate::state::App;

/// What the program reads when the assistant is not there (not started yet, or its connection just ended).
pub const AWAY: &str = "Der Assistent von BitsOS ist gerade nicht erreichbar. Frag gleich noch einmal.";
/// What the program reads when the assistant answered in a way bitscomp cannot read.
pub const UNREAD: &str = "Die Antwort des Assistenten war nicht zu lesen.";

/// A line's question on its way: its number on the assistant's connection, the program's id, whether the question
/// itself went (its pictures go before), and whether the connection it began on is gone (it is answered then, never
/// sent on a new one).
#[derive(Clone, Copy)]
struct Open {
    n: u64,
    id: u64,
    asked: bool,
    lost: bool,
}

#[derive(Default)]
pub struct Asks {
    next: u64,
    /// By line.
    open: HashMap<u64, Open>,
}

impl Asks {
    /// Line `link`'s question `id`, made when its first picture or the question comes. Err: the line has another
    /// question open.
    fn of(&mut self, link: u64, id: u64) -> Result<&mut Open, String> {
        match self.open.entry(link) {
            Entry::Occupied(e) if e.get().id == id => Ok(e.into_mut()),
            Entry::Occupied(e) => Err(format!("question {id} while question {} waits for its answer", e.get().id)),
            Entry::Vacant(e) => {
                self.next += 1;
                Ok(e.insert(Open { n: self.next, id, asked: false, lost: false }))
            }
        }
    }

    /// The line whose question has the number `n`.
    fn line_of(&self, n: u64) -> Option<u64> {
        self.open.iter().find(|(_, o)| o.n == n).map(|(link, _)| *link)
    }
}

/// A string as JSON text.
fn quoted(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

impl App {
    /// A request to the assistant; false when it is not connected.
    fn pwin_to_assist(&mut self, line: String) -> bool {
        match &self.assist_client {
            Some(c) if self.assist.up => {
                c.send(line);
                true
            }
            _ => false,
        }
    }

    /// One picture of line `no`'s question `id`, on to the assistant. Err: the line broke a rule.
    pub(crate) fn pwin_picture(&mut self, no: u64, id: u64, data: &str) -> Result<(), String> {
        let o = *self.pwin.asks.of(no, id)?;
        if o.asked {
            return Err(format!("a picture for question {id}, which was asked already"));
        }
        if o.lost {
            return Ok(());
        }
        // op and id first: a line too long for the assistant's memory is still answered as this question's.
        if !self.pwin_to_assist(format!(r#"{{"op":"program_picture","id":{},"data":{}}}"#, o.n, quoted(data))) {
            self.pwin.asks.of(no, id)?.lost = true;
        }
        Ok(())
    }

    /// Line `no`'s question `id`, on to the assistant with the program's name. Err: the line broke a rule.
    pub(crate) fn pwin_ask(&mut self, no: u64, id: u64, schema: &serde_json::Value, text: &str) -> Result<(), String> {
        let l = self.pwin.link(no).ok_or("the line is gone")?;
        let name = l.program().ok_or("a question before the hello")?.name.clone();
        let o = *self.pwin.asks.of(no, id)?;
        if o.asked {
            return Err(format!("the question {id} was asked already"));
        }
        if o.lost {
            self.pwin_answer(no, Outcome::NoAnswer(AWAY.into()));
            return Ok(());
        }
        let n = o.n;
        let line = format!(r#"{{"op":"program","id":{n},"program":{},"schema":{schema},"text":{}}}"#, quoted(&name), quoted(text));
        if self.pwin_to_assist(line) {
            self.pwin.asks.of(no, id)?.asked = true;
            eprintln!("bitscomp: program {name} (line {no}) asks question {id} as {n}");
        } else {
            self.pwin_answer(no, Outcome::NoAnswer(AWAY.into()));
        }
        Ok(())
    }

    /// The question of line `link` ends with `outcome`, which its program gets.
    fn pwin_answer(&mut self, link: u64, outcome: Outcome) {
        let Some(o) = self.pwin.asks.open.remove(&link) else { return };
        self.pwin_send_frame(link, progwin::msg::encode(&ToProg::Answer { id: o.id, outcome }));
    }

    /// The assistant's line about a program's question (`op` `program`): its answer.
    pub(crate) fn pwin_answered(&mut self, j: &Json) {
        let Some(link) = j.get("id").and_then(Json::as_u64).and_then(|n| self.pwin.asks.line_of(n)) else {
            // A question whose line ended (it was stopped) or a refusal of bitscomp's own request.
            eprintln!("bitscomp: assist: a program's answer for no open question: {}", svcevents::q(&j.to_string()));
            return;
        };
        let code = j.get("code").and_then(Json::as_i64);
        let outcome = match code {
            Some(0) => j.get("value").map(|v| serde_json::from_str(&v.to_string())).and_then(Result::ok).map(Outcome::Fits),
            Some(c) => j.get("message").and_then(Json::as_str).and_then(|m| Outcome::of_code(c, m.to_string())),
            None => None,
        };
        let outcome = outcome.unwrap_or_else(|| {
            crate::report::warn("prog.answer_unread", &format!("line={link} answer={}", svcevents::q(&j.to_string())));
            Outcome::NoAnswer(UNREAD.into())
        });
        self.pwin_answer(link, outcome);
    }

    /// Line `no` ends: its question stops (the assistant answers a stopped one, which then finds no line).
    pub(crate) fn pwin_asks_end(&mut self, no: u64) {
        if let Some(o) = self.pwin.asks.open.remove(&no).filter(|o| !o.lost) {
            // Not connected: the assistant's end of the connection stopped it already.
            self.pwin_to_assist(format!(r#"{{"op":"program_cancel","id":{}}}"#, o.n));
        }
    }

    /// The connection to the assistant ended: no answer comes for what was asked on it, and what was not asked yet
    /// lost its pictures there.
    pub(crate) fn pwin_assist_gone(&mut self) {
        let asked: Vec<u64> = self.pwin.asks.open.iter().filter(|(_, o)| o.asked).map(|(link, _)| *link).collect();
        for link in asked {
            self.pwin_answer(link, Outcome::NoAnswer(AWAY.into()));
        }
        for o in self.pwin.asks.open.values_mut() {
            o.lost = true;
        }
    }
}

//! `assist --once [--json-schema FILE] [--image FILE]... [--role ROLE] "TEXT"`: one question, the answer on stdout,
//! everything else on stderr. For scripts, tests and programs: nobody can be asked, so a tool call that needs a yes
//! is refused and said so.
//!
//! With one of the three flags a program asks: no tools are offered, the program's own prompt stands in for the
//! chat's, a helper keeps nothing of it (`keep: false`), and a picture its helper does not take ends the answer. With
//! `--json-schema` stdout gets exactly one JSON value that fits the schema ([`crate::form`]); an answer that does not
//! fit is asked once more, naming the fault.
//!
//! Exit code 0: a whole answer; 1: no answer (the reason on stderr); 2: a wrong call (a flag, a file, a schema);
//! 3: an answer that was cut, refused, ended early or is empty; 4: the second answer did not fit the schema either.
//!
//! A program with its own window asks over its line instead (`serve::program`): the same engine ([`answer`]), the
//! same checks ([`args`]), the same outcomes.

pub mod args;

use crate::conv::{Image, Stop};
use crate::engine::{Answer, Session, Ui};
use crate::form::{self, Form};
use crate::json::Json;
use crate::provider::Place;
use crate::settings::Settings;
use crate::term::wrap;
use crate::tools::ToolSource;
use std::io::Write;

/// Where a program's question tells what happens: stdout and stderr for `assist --once`, the program's line for
/// `assist serve` (`serve::program`). One engine behind both: [`answer`].
pub trait Sink {
    /// A piece of an answer without a form, cleaned of control characters (with a form the answer is held).
    fn text(&mut self, clean: &str);
    /// A sentence about the question (German).
    fn note(&mut self, line: &str);
    /// A technical line for the log.
    fn log(&mut self, line: &str);
    /// Whoever asked is gone or stopped the question.
    fn cancelled(&mut self) -> bool;
}

/// How a question got no whole answer: the exit code and the sentence why.
#[derive(Debug, PartialEq)]
pub struct Failed {
    pub code: i32,
    pub why: String,
}

struct Plain<'s> {
    /// With a form the answer is held here for the fit check instead of going out as it comes.
    held: Option<String>,
    /// The last sentence said: why an answer that ended early ended (code 3).
    last: String,
    sink: &'s mut dyn Sink,
}

impl Ui for Plain<'_> {
    fn text(&mut self, delta: &str) {
        if let Some(held) = &mut self.held {
            held.push_str(delta);
            return;
        }
        // The answer is data: no control character of it reaches a terminal behind stdout.
        let clean = wrap::clean(delta);
        if !clean.is_empty() {
            self.sink.text(&clean);
        }
    }
    fn note(&mut self, line: &str) {
        let line = wrap::clean(line);
        self.sink.note(&line);
        self.last = line;
    }
    fn log(&mut self, line: &str) {
        self.sink.log(&wrap::clean(line));
    }
    fn ask(&mut self, _question: &str) -> Answer {
        Answer::CannotAsk
    }
    fn cancelled(&mut self) -> bool {
        self.sink.cancelled()
    }
    fn provider(&mut self, id: &str, _place: Place, notice: bool) {
        if notice {
            self.sink.note(&wrap::clean(&format!("geht an {id}")));
        }
    }
}

/// None when the answer ended whole, else how it did not.
fn ended(r: Result<Stop, String>, ui: &Plain) -> Option<Failed> {
    match r {
        Ok(Stop::End) => None,
        // Cut at the length limit, refused, ended early or empty (said as a note): a script must not take what is
        // on stdout for a whole answer.
        Ok(_) => Some(Failed { code: 3, why: ui.last.clone() }),
        Err(why) => Some(Failed { code: 1, why }),
    }
}

/// One question of a program through the engine: with `form`, the one JSON value that fits it (asked once more,
/// naming the fault, when the first answer does not); without, None once the whole answer went to the sink.
pub fn answer(session: &mut Session, form: Option<&Form>, text: &str, images: Vec<Image>, sink: &mut dyn Sink) -> Result<Option<Json>, Failed> {
    session.conv.schema = form.map(|f| f.schema().clone());
    let mut ui = Plain { held: form.map(|_| String::new()), last: String::new(), sink };
    let r = session.ask_with(text, images, &mut ui);
    if let Some(f) = ended(r, &ui) {
        return Err(f);
    }
    let Some(form) = form else { return Ok(None) };
    fitting(form, session, &mut ui).map(Some)
}

/// The same with `form`: the one JSON value that fits it.
pub fn fitting_answer(session: &mut Session, form: &Form, text: &str, images: Vec<Image>, sink: &mut dyn Sink) -> Result<Json, Failed> {
    answer(session, Some(form), text, images, sink).map(|v| v.expect("with a form a whole answer is the value that fits"))
}

/// `assist --once`'s sink: the answer on stdout, every sentence on stderr.
struct Std {
    ends_with_newline: bool,
}

fn out(text: &str) {
    let mut out = std::io::stdout().lock();
    // A reader that went (a closed pipe) is no news; anything else is said on stderr, this mode's way.
    if let Err(e) = out.write_all(text.as_bytes()).and_then(|()| out.flush())
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        eprintln!("assist: stdout: {e}");
    }
}

impl Sink for Std {
    fn text(&mut self, clean: &str) {
        self.ends_with_newline = clean.ends_with('\n');
        out(clean);
    }
    fn note(&mut self, line: &str) {
        eprintln!("assist: {line}");
    }
    fn log(&mut self, line: &str) {
        eprintln!("assist: log {line}");
    }
    fn cancelled(&mut self) -> bool {
        false
    }
}

pub fn run(settings: &dyn Settings, tools: &dyn ToolSource, budget: usize, words: &[&str]) -> i32 {
    let read = || -> Result<_, String> {
        let a = args::parse(words)?;
        let form = a.schema.map(args::read_form).transpose()?;
        let images = a.images.iter().map(|f| args::read_image(f)).collect::<Result<Vec<Image>, _>>()?;
        Ok((a, form, images))
    };
    let (a, form, images) = match read() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("assist: {e}");
            return 2;
        }
    };
    let mut sink = Std { ends_with_newline: true };
    // What the greeting says is about the tools, which a program's question has none of.
    if !a.program() {
        let (note, log) = tools.greeting();
        if let Some(n) = note {
            sink.note(&wrap::clean(&n));
        }
        if let Some(l) = log {
            sink.log(&wrap::clean(&l));
        }
    }
    let mut session = Session::new(settings, tools, budget);
    session.program = a.program();
    session.role = a.role.unwrap_or("chat").into();
    let r = answer(&mut session, form.as_ref(), a.text, images, &mut sink);
    if form.is_none() && !sink.ends_with_newline {
        println!();
    }
    match r {
        Ok(Some(v)) => {
            out(&format!("{}\n", wrap::clean(&v.to_text())));
            0
        }
        Ok(None) => 0,
        // Code 3's sentence was a note already.
        Err(Failed { code: 3, .. }) => 3,
        Err(Failed { code, why }) => {
            eprintln!("assist: {why}");
            code
        }
    }
}

/// The answer held so far, taken out; the place stays for the next one.
fn take_held(ui: &mut Plain) -> String {
    std::mem::take(ui.held.as_mut().expect("with a form the answer is held from the start"))
}

/// The held answer when it fits, else the one after the repair question.
fn fitting(form: &Form, session: &mut Session, ui: &mut Plain) -> Result<Json, Failed> {
    let first = take_held(ui);
    let fault = match form.fits(&first) {
        Ok(v) => return Ok(v),
        Err(f) => f,
    };
    ui.log(&format!("answer does not fit the schema: {fault}; asked once more"));
    if let Some(f) = ended(session.ask(&form::repair(&fault), ui), ui) {
        return Err(f);
    }
    let second = take_held(ui);
    form.fits(&second).map_err(|fault| Failed { code: 4, why: format!("Die Antwort passt auch beim zweiten Mal nicht zum Schema ({fault}).") })
}

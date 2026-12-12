//! The messages of the line. Each frame's body is one JSON value (serde_json, strict: an unknown field or kind is
//! refused, never skipped). The first frame each way is a hello with the version; a peer of another version, a
//! broken frame or a look that breaks a limit ends the line with a plain reason (`ToProg::Bye`).

use serde::{Deserialize, Serialize};

use crate::look::{Look, Node};
use crate::svc::{Kind, Note, Pages, Pick};

/// The line's version: both hellos carry it, and only the same number is spoken.
pub const VERSION: u32 = 1;

/// The bounds of a question (`Picture`, `Ask`), declared once for both ends: the assistant holds every question to
/// them (`assist --once` and a program's question over its line alike), and a program checks them before it sends,
/// so it can say the size instead of a refusal from afar.
///
/// The most pictures of one question.
pub const ASK_PICTURES_MAX: usize = 8;
/// The biggest picture of a question in bytes, 7.5 MB: its base64 is 10 MB, the smallest per-picture limit of the
/// providers that take pictures (the Claude API answers a bigger one with 400 `invalid_request_error`, its vision
/// documentation, "Request limits"; OpenAI and Gemini name only a limit per request).
pub const ASK_PICTURE_MAX: usize = 7_500_000;
/// The longest question's words in bytes: `assist --once` takes them as one argument, and exec takes no argument
/// string longer than MAX_ARG_STRLEN (131072 bytes, its closing NUL included); a question over the line is held to
/// the same, so both ways take the same questions.
pub const ASK_TEXT_MAX: usize = 128 * 1024 - 1;

/// Program to bitscomp.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ToDesk {
    /// First and once: the version and the window (the `X-BitsOS-Window` id of the program's `.desktop` file).
    Hello { version: u32, window: String },
    /// The whole window, in place of what was there.
    Look(Look),
    /// One part, in place of the part with its id (which must be in the look already).
    Patch(Node),
    /// First and once, in place of the hello: the line of the window's service (its `.desktop` file's
    /// `X-BitsOS-Serve`), judged as its window is (the same window id), which opens no window and sends no look,
    /// only requests and questions.
    Serve { version: u32, window: String },
    /// A notification under the program's name (svc.rs); not answered.
    Notify(Note),
    /// A file Georg picks in BitsOS's file dialog; answered `picked`, `cancelled` or `refused`.
    Pick(Pick),
    /// A PDF made into pictures; answered with each `page`, or `refused`.
    Pages(Pages),
    /// One picture of question `id` (the bytes of a PNG or JPEG as base64), sent before the question itself. bitscomp
    /// hands each on as it comes; the bounds (how many, how big) are the assistant's, which answers a picture past
    /// them as a wrong question.
    Picture { id: u64, data: String },
    /// A question to the AI Georg set up (Georg 08.12., "Weg 1: eigener Zugang"): the answer is one JSON value that
    /// fits `schema`, the pictures sent with this id go with it. bitscomp answers each with `ToProg::Answer`. A line
    /// asks one question at a time: a picture or question of another id before that answer breaks its rules.
    Ask { id: u64, schema: serde_json::Value, text: String },
}

/// How a question ended: the outcomes of `assist --once`'s exit codes, each but the first with the assistant's
/// German sentence (no provider, key or setting of the AI is in it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    /// 0: one JSON value that fits the schema.
    Fits(serde_json::Value),
    /// 1: no answer (the AI is not reachable now, the question was stopped); asking later may answer.
    NoAnswer(String),
    /// 2: a wrong question (the schema, a picture, the length); asking the same again gets the same.
    WrongCall(String),
    /// 3: the answer was cut, refused or empty.
    Cut(String),
    /// 4: the second answer did not fit the schema either.
    Unfit(String),
}

impl Outcome {
    /// The outcome of exit code `code` with its sentence; None for a code `assist --once` does not end with.
    pub fn of_code(code: i64, why: String) -> Option<Outcome> {
        Some(match code {
            1 => Outcome::NoAnswer(why),
            2 => Outcome::WrongCall(why),
            3 => Outcome::Cut(why),
            4 => Outcome::Unfit(why),
            _ => return None,
        })
    }
}

/// What happened in the window, or to one of the program's requests. Only bitscomp makes them: from Georg's clicks,
/// wheel and keys in this window, and from the services' work (svc.rs).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    /// A button or an icon button.
    Pressed { id: String },
    /// A list's row (its place in the list).
    RowChosen { id: String, row: u32 },
    /// A tab of a tab bar, an item of a side bar.
    TabChosen { id: String, index: u32 },
    Toggled { id: String, on: bool },
    /// A field's text after each key or paste.
    FieldChanged { id: String, text: String },
    /// Enter in a field.
    FieldSubmitted { id: String, text: String },
    /// The confirm dialog's answer: `ok` true for its own button, false for Abbrechen or Esc.
    Answered { id: String, ok: bool },
    /// A key while the window has the focus and no field takes it: its xkb name, the text it types (may be empty)
    /// and the modifiers. bitscomp's own shortcuts never come here.
    Key { key: String, text: String, ctrl: bool, alt: bool, shift: bool },
    /// The window's content size in logical pixels, the output's scale in percent and the theme's mode; sent first
    /// after the hello and whenever one of them changes. The look needs none of it (bitscomp lays it out).
    Geometry { width: u32, height: u32, scale_percent: u32, dark: bool },
    /// A picture of the look could not be shown (the window shows its alt text in a placeholder).
    ImageFailed { id: String, why: String },
    /// Georg closed the window; the line ends after this.
    Closed,
    /// The file Georg picked for request `id`: its name (never a path) and kind, its bytes as base64.
    Picked { id: String, name: String, kind: Kind, bytes: String },
    /// Page `index` (from 0) of `count` of request `id`'s PDF, a PNG as base64; the last has `index + 1 == count`.
    Page { id: String, index: u32, count: u32, png: String },
    /// Georg cancelled the file dialog of request `id`.
    Cancelled { id: String },
    /// Request `id` was not done, and why (a German sentence for Georg).
    Refused { id: String, why: String },
}

/// bitscomp to program.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ToProg {
    Hello { version: u32 },
    Event(Event),
    /// The answer to the question `id` of this line.
    Answer { id: u64, outcome: Outcome },
    /// The line ends, and why (a refusal, a broken frame, a look over a limit).
    Bye { why: String },
}

/// A message as its frame.
pub fn encode<T: Serialize>(m: &T) -> Vec<u8> {
    let mut v = crate::frame::open();
    // Writing into a Vec cannot fail, and these types have only string keys.
    serde_json::to_writer(&mut v, m).expect("a message is always JSON");
    crate::frame::seal(v)
}

/// A body as a message, or the reason it is none.
pub fn decode<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, String> {
    serde_json::from_slice(body).map_err(|e| format!("a broken message: {e}"))
}

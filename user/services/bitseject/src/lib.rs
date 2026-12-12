//! bitseject (Georg 28.11.2026): only the file view may eject a stick, and only a USB stick BitsOS mounted below
//! /media. The service runs as root (init starts it, `serve`) on `SOCKET`, which the person may connect to; who
//! asks is the kernel's answer, never the message's (`peer`): uid 1000, the program bitscomp as the kernel recorded
//! it at connect, its argv `page dateien` (the file view's own process, not the compositor that shares its file),
//! in bitseject's own user and mount namespace. What it ejects is checked against the mount table and the kernel's own list
//! of sticks (`target`), then written to `/sys/bitsos/eject`; the kernel checks once more and does the work
//! (crates/fs-fat/src/media.rs): written back, unmounted, flushed and taken off the system, or EBUSY while a file
//! on the stick is in use. The answer is one line the file view shows as it is (`client::ask`).
//!
//! Protocol: one request line `eject <path>`, one answer line `ok <text>` or `no <text>`, then the connection ends.
#![forbid(unsafe_code)]

pub mod client;
pub mod peer;
pub mod serve;
pub mod target;

/// The service's socket (mode 0666: the person's file view connects; the peer check decides).
pub const SOCKET: &str = "/run/bitsos/eject.sock";
/// The kernel's eject attribute: read, the sticks' mount points; written (root), the one to eject.
pub const KERNEL: &str = "/sys/bitsos/eject";
/// A request line is at most this long (a mount point below /media is short; a longer line is not understood).
pub const REQUEST_MAX: usize = 4096;

/// What the file view shows after asking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// The stick is unmounted, written and off the system: it may be pulled.
    pub ok: bool,
    pub text: String,
}

impl Answer {
    pub fn yes(text: &str) -> Answer {
        Answer { ok: true, text: text.into() }
    }
    pub fn no(text: &str) -> Answer {
        Answer { ok: false, text: text.into() }
    }

    /// The answer line (without its newline).
    pub fn line(&self) -> String {
        format!("{} {}", if self.ok { "ok" } else { "no" }, self.text)
    }

    /// An answer line as `line` writes it.
    pub fn parse(line: &str) -> Option<Answer> {
        let line = line.strip_suffix('\n').unwrap_or(line);
        match line.split_once(' ') {
            Some(("ok", t)) => Some(Answer::yes(t)),
            Some(("no", t)) => Some(Answer::no(t)),
            _ => None,
        }
    }
}

/// The path of a request line (`eject <path>`), or None for any other line.
pub fn request(line: &str) -> Option<&str> {
    line.strip_suffix('\n').unwrap_or(line).strip_prefix("eject ").filter(|p| !p.is_empty() && !p.contains(['\n', '\0']))
}

/// The answers' words (German, what Georg reads in the file view's status line).
pub mod say {
    pub const SAFE: &str = "Der Stick kann jetzt abgezogen werden.";
    pub const BUSY: &str = "Der Stick wird noch benutzt: erst die Dateien und Ordner darauf schließen, dann noch einmal auswerfen.";
    pub const UNSAFE: &str = "Der Stick ist ausgehängt, aber das Schreiben ging schief: was zuletzt gespeichert wurde, fehlt vielleicht darauf.";
    pub const GONE: &str = "Der Stick ist schon weg.";
    pub const ALREADY: &str = "Der Stick wird schon ausgeworfen.";
    pub const NOT_A_STICK: &str = "Dort ist kein USB-Stick eingehängt, den BitsOS auswerfen kann.";
    pub const NOT_YOU: &str = "Nur die Dateiansicht darf Sticks auswerfen.";
    pub const NOT_UNDERSTOOD: &str = "Die Anfrage war nicht verständlich.";
}

#[cfg(test)]
mod tests;

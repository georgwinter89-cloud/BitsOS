//! The one HTTP/1.1 client of BitsOS's programs (UL-H): GET and POST over TCP or TLS (rustls with the ring
//! provider), std only and blocking, one request per connection (`Connection: close`). Every wait ends at the
//! caller's deadline, after the caller's longest silence, or when the caller cancels; every buffer is bounded.
//! assist (its providers and `web_holen`), user/tools/fetch and fritzd use it; fritzd also its digest login
//! (`digest`) and the verifier that pins one LAN host's self-signed certificate (`pin`).
//!
//! What it leaves to its callers, because they differ: which addresses a name may lead to (`resolve` gives them, the
//! caller checks them, `Conn::open` connects only to those, through the plain connect system call that the kernel's
//! policy check sees: R9), and redirects (a 3xx is an answer like any other: assist's engine never follows one,
//! `web_holen` follows them on the same host, fetch everywhere but from https to plain http). Errors are values
//! (`NetError`, `UrlError`); the callers word and report them.
#![forbid(unsafe_code)]

pub mod conn;
pub mod digest;
pub mod frame;
pub mod http;
pub mod pin;
pub mod sse;
pub mod tls;
pub mod url;

pub use conn::{CONNECT, Conn, resolve};
pub use url::{Url, UrlError, is_private};

use std::time::{Duration, Instant};

/// What a caller allows one exchange: until when, the longest silence of the other side, how many bytes, and a
/// question asked while waiting. Every caller sets `deadline` or `idle` (assist the first; fetch the second and,
/// with `--max-time`, the first too), so no wait is without an end.
#[derive(Clone, Copy)]
pub struct Ctl<'a> {
    pub deadline: Option<Instant>,
    /// A read, write or handshake that makes no progress this long ends with `NetError::Silent`.
    pub idle: Option<Duration>,
    pub budget: usize,
    pub cancel: &'a dyn Fn() -> bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    Dns(String),
    /// The other side or the network refused the connect.
    Connect(String),
    /// No address answered the connect in the time given for it.
    NoAnswer(String),
    /// TLS failed for a reason other than the clock.
    Tls(String),
    /// The certificate is not valid at this machine's time (V2 without a clock source counts from 1970).
    Clock(String),
    /// The caller's deadline passed.
    Timeout,
    /// The other side said nothing for the caller's `idle`.
    Silent,
    Cancelled,
    /// The request could not be sent whole.
    Send(String),
    /// The connection ended in the middle of the answer.
    Cut(String),
    Protocol(String),
    /// More than the budget.
    TooBig,
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Dns(m) | NetError::Connect(m) | NetError::NoAnswer(m) | NetError::Tls(m) | NetError::Cut(m) | NetError::Protocol(m) => f.write_str(m),
            NetError::Clock(m) => write!(f, "certificate not valid at this time ({m})"),
            NetError::Timeout => f.write_str("deadline reached"),
            NetError::Silent => f.write_str("nothing received"),
            NetError::Cancelled => f.write_str("cancelled"),
            NetError::Send(m) => write!(f, "sending the request: {m}"),
            NetError::TooBig => f.write_str("more than the memory budget"),
        }
    }
}

impl std::error::Error for NetError {}

impl NetError {
    /// The error behind an `io::Error` of this crate's readers (`Conn`, `frame::Body`): the `NetError` the
    /// connection put there, a cut for an early end, a protocol error for malformed framing.
    pub fn from_io(e: std::io::Error) -> NetError {
        use std::io::ErrorKind;
        let e = match e.downcast::<NetError>() {
            Ok(n) => return n,
            Err(e) => e,
        };
        match e.kind() {
            ErrorKind::UnexpectedEof => NetError::Cut(e.to_string()),
            ErrorKind::InvalidData => NetError::Protocol(e.to_string()),
            _ => conn::tls_error(&e).unwrap_or_else(|| NetError::Cut(e.to_string())),
        }
    }

    /// For the `io::Read` and `io::Write` of a connection; `from_io` takes it out again.
    fn into_io(self) -> std::io::Error {
        let kind = match self {
            NetError::Timeout | NetError::Silent => std::io::ErrorKind::TimedOut,
            NetError::Cut(_) => std::io::ErrorKind::UnexpectedEof,
            _ => std::io::ErrorKind::Other,
        };
        std::io::Error::new(kind, self)
    }
}

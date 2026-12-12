//! What a handler answers, how it goes on the wire, and static bytes with their ETag.

use crate::server::Request;
use mcp_wire::http::reason;

/// An answer: status, headers in their order, body. Content-Length and Connection are the server's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The connection ends after this answer.
    pub close: bool,
}

impl Answer {
    pub fn new(status: u16) -> Answer {
        Answer { status, headers: Vec::new(), body: Vec::new(), close: false }
    }

    pub fn bytes(status: u16, content_type: &str, body: Vec<u8>) -> Answer {
        Answer::new(status).header("Content-Type", content_type).body(body)
    }

    pub fn json(status: u16, body: String) -> Answer {
        Answer::bytes(status, "application/json", body.into_bytes())
    }

    pub fn header(mut self, name: &str, value: &str) -> Answer {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    pub fn body(mut self, body: Vec<u8>) -> Answer {
        self.body = body;
        self
    }

    /// Ends the connection after this answer.
    pub fn closing(mut self) -> Answer {
        self.close = true;
        self
    }

    /// A refusal: no body, the connection closes.
    pub(crate) fn refusal(status: u16) -> Answer {
        let a = Answer::new(status).closing();
        if status == 401 { a.header("WWW-Authenticate", "Bearer") } else { a }
    }

    /// The head as it goes out; None when a handler's header would break a line (it is answered 500 instead).
    pub(crate) fn head(&self, close: bool) -> Option<Vec<u8>> {
        let clean = |s: &str| !s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0);
        if !self.headers.iter().all(|(k, v)| !k.is_empty() && clean(k) && !k.contains([':', ' ']) && clean(v)) {
            return None;
        }
        let mut s = format!("HTTP/1.1 {} {}\r\n", self.status, reason(self.status));
        for (k, v) in &self.headers {
            s.push_str(&format!("{k}: {v}\r\n"));
        }
        // 304 names no length: its body is the one it stands for (RFC 9110 8.6), and it has none here.
        if self.status != 304 {
            s.push_str(&format!("Content-Length: {}\r\n", self.body.len()));
        }
        s.push_str(if close { "Connection: close\r\n\r\n" } else { "Connection: keep-alive\r\n\r\n" });
        Some(s.into_bytes())
    }
}

/// Bytes served as they are, with a strong ETag (the start of their SHA-256) so a client asks once per change.
pub(crate) struct Static {
    content_type: String,
    bytes: Vec<u8>,
    etag: String,
}

impl Static {
    pub fn new(content_type: &str, bytes: Vec<u8>) -> Static {
        let d = ring::digest::digest(&ring::digest::SHA256, &bytes);
        let hex: String = d.as_ref()[..16].iter().map(|b| format!("{b:02x}")).collect();
        Static { content_type: content_type.to_string(), bytes, etag: format!("\"{hex}\"") }
    }

    /// 304 when `If-None-Match` names this ETag (weak comparison, as RFC 9110 13.1.2 wants for it) or `*`.
    pub fn answer(&self, r: &Request) -> Answer {
        let hit = r.headers_named("if-none-match").flat_map(|v| v.split(',')).map(str::trim).any(|t| t == "*" || t.strip_prefix("W/").unwrap_or(t) == self.etag);
        let base = if hit { Answer::new(304) } else { Answer::bytes(200, &self.content_type, self.bytes.clone()) };
        base.header("ETag", &self.etag).header("Cache-Control", "no-cache")
    }
}

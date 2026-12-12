//! One HTTP/1.1 exchange on a connection: the request, then the answer's head and its body, piece by piece or as a
//! `Read`. `Connection: close` always: one request per connection keeps the framing simple and a key never waits
//! in an idle socket.

use crate::conn::Conn;
use crate::frame::{self, Body, Framing, Head};
use crate::{NetError, Url};
use std::io::{BufReader, Read};

/// The most bytes one `Response::read` hands out.
const PIECE: usize = 16 * 1024;

/// Header names and values a request may carry: no line breaks or NUL (a value from a setting or a flag must not
/// add a header of its own).
fn clean(s: &str) -> bool {
    !s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
}

/// The request's head: the request line, Host, `Connection: close`, Content-Length when there is a body, then the
/// caller's headers in their order.
pub fn request_head(method: &str, host: &str, target: &str, headers: &[(String, String)], body_len: Option<usize>) -> Result<Vec<u8>, NetError> {
    let names_ok = headers.iter().all(|(k, v)| !k.is_empty() && clean(k) && !k.contains([':', ' ']) && clean(v));
    if !clean(method) || !clean(host) || !clean(target) || target.contains(' ') || !names_ok {
        return Err(NetError::Protocol("a header or the path contains a line break".into()));
    }
    let mut req = format!("{method} {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    if let Some(n) = body_len {
        req.push_str(&format!("Content-Length: {n}\r\n"));
    }
    for (k, v) in headers {
        req.push_str(k);
        req.push_str(": ");
        req.push_str(v);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    Ok(req.into_bytes())
}

/// A POST of `body` to `target` (path and query as they go on the request line).
pub fn post<'a>(conn: Conn<'a>, url: &Url, target: &str, headers: &[(String, String)], body: &[u8]) -> Result<Response<'a>, NetError> {
    send(conn, "POST", url, target, headers, Some(body))
}

/// A GET of `target`.
pub fn get<'a>(conn: Conn<'a>, url: &Url, target: &str, headers: &[(String, String)]) -> Result<Response<'a>, NetError> {
    send(conn, "GET", url, target, headers, None)
}

pub fn send<'a>(mut conn: Conn<'a>, method: &str, url: &Url, target: &str, headers: &[(String, String)], body: Option<&[u8]>) -> Result<Response<'a>, NetError> {
    let mut req = request_head(method, &url.host_header(), target, headers, body.map(<[u8]>::len))?;
    req.extend_from_slice(body.unwrap_or_default());
    conn.write_all(&req)?;
    Response::read_head(conn)
}

/// An answer: its head, and its body as the head frames it.
pub struct Response<'a> {
    pub status: u16,
    pub reason: String,
    head: Head,
    framing: Framing,
    body: Body<BufReader<Conn<'a>>>,
    budget: usize,
}

impl<'a> Response<'a> {
    /// The answer to a request that went out on `conn` (interim 1xx heads skipped).
    pub fn read_head(conn: Conn<'a>) -> Result<Response<'a>, NetError> {
        let budget = conn.budget();
        let mut r = BufReader::with_capacity(PIECE, conn);
        let head = frame::read_head(&mut r)?;
        let framing = head.framing()?;
        Ok(Response { status: head.status, reason: head.reason.clone(), framing, body: Body::new(r, framing), head, budget })
    }

    /// The first header of that name (any case).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.get(name)
    }

    /// The body's length when the head names it.
    pub fn length(&self) -> Option<u64> {
        if let Framing::Length(n) = self.framing { Some(n) } else { None }
    }

    /// The next piece of the body; empty at its end. A body that stops before its framing says so is `Cut`.
    pub fn read(&mut self) -> Result<Vec<u8>, NetError> {
        let mut piece = vec![0u8; PIECE];
        let n = self.body.read(&mut piece).map_err(NetError::from_io)?;
        piece.truncate(n);
        Ok(piece)
    }

    /// The whole body (an error answer, a page), bounded by the budget.
    pub fn read_all(&mut self) -> Result<Vec<u8>, NetError> {
        self.whole(false)
    }

    /// `read_all`, except that a body framed by the close also ends whole when the TLS server closes without
    /// close_notify. Only for a caller that checks the body's end itself: fritzd, since the FRITZ!Box never sends
    /// close_notify and frames its host list by the close (measured at Georg's box 10.12.), and a cut XML list
    /// does not parse. A body framed by its length or chunks that stops early is still `Cut`.
    pub fn read_all_to_close(&mut self) -> Result<Vec<u8>, NetError> {
        self.whole(true)
    }

    fn whole(&mut self, ragged_ends: bool) -> Result<Vec<u8>, NetError> {
        let mut all = Vec::new();
        loop {
            let piece = match self.read() {
                Err(NetError::Cut(_)) if ragged_ends && self.framing == Framing::Close && self.body.get_ref().get_ref().closed_without_notify() => return Ok(all),
                r => r?,
            };
            if piece.is_empty() {
                return Ok(all);
            }
            all.extend_from_slice(&piece);
            if all.len() > self.budget {
                return Err(NetError::TooBig);
            }
        }
    }
}

impl Read for Response<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.body.read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// The request is HTTP/1.1 with Host and `Connection: close` first and the caller's headers after them in
    /// their order; without it a server would keep the connection or see a header twice.
    #[test]
    fn request_is_http11_with_close() {
        let r = String::from_utf8(request_head("GET", "h:81", "/a?b", &h(&[("Accept", "*/*"), ("X", "y")]), None).unwrap()).unwrap();
        assert_eq!(r, "GET /a?b HTTP/1.1\r\nHost: h:81\r\nConnection: close\r\nAccept: */*\r\nX: y\r\n\r\n");
        let r = String::from_utf8(request_head("POST", "h", "/v1/x", &[], Some(12)).unwrap()).unwrap();
        assert_eq!(r, "POST /v1/x HTTP/1.1\r\nHost: h\r\nConnection: close\r\nContent-Length: 12\r\n\r\n");
    }

    /// A line break, a NUL or a colon where it does not belong is refused before a byte goes out: a value from a
    /// setting or a flag cannot add a header or a second request.
    #[test]
    fn header_injection_is_refused() {
        for (target, headers) in [
            ("/a\r\nX: y", h(&[])),
            ("/a b", h(&[])),
            ("/a", h(&[("X", "1\r\nEvil: 2")])),
            ("/a", h(&[("X\n", "1")])),
            ("/a", h(&[("X: y", "1")])),
            ("/a", h(&[("", "1")])),
            ("/a", h(&[("X", "a\0b")])),
        ] {
            assert!(matches!(request_head("GET", "h", target, &headers, None), Err(NetError::Protocol(_))), "{target:?} {headers:?}");
        }
        assert!(request_head("GET", "h\r\nX: 1", "/", &[], None).is_err());
    }
}

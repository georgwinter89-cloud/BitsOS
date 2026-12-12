//! One connection: the TLS handshake, then requests until the client closes, the server stops, the connection
//! gives way, or a deadline passes. Reads wait at most a [`SLICE`] at a time, so the deadline (not a blocking
//! read) ends a slow sender, and giving way and stopping are seen promptly.

use crate::answer::Answer;
use crate::server::{Found, Request, Server, Slot};
use mcp_wire::http::{bearer, empty_lines, head_end, says_close};
use mcp_wire::slot::{BUSY, HEAD, IDLE};
use rustls::ServerConnection;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SLICE: Duration = Duration::from_millis(100);
const READ_CHUNK: usize = 16 * 1024;
/// How long a refused connection is read away before it is closed: closing with unread bytes makes the kernel
/// send a reset that can swallow the refusal before the client reads it.
const LINGER: Duration = Duration::from_millis(200);
/// A body past the limit is read away this long at most (ctxd's bound), and at most 16 times the limit.
const DRAIN: Duration = Duration::from_secs(1);
/// The first byte of a TLS record that carries a handshake (RFC 8446 5.1).
const TLS_HANDSHAKE: u8 = 0x16;

/// The peer already went: its absence, nothing to report.
pub(crate) fn peer_gone(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::NotConnected | ErrorKind::UnexpectedEof)
}

fn waiting(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted)
}

/// `Host` names one of `names` (lower case), with `port` or none.
pub(crate) fn host_ok(host: &str, port: u16, names: &[String]) -> bool {
    let h = host.to_ascii_lowercase();
    let (name, p) = match h.rsplit_once(':') {
        Some((n, p)) if !n.ends_with(':') && !p.contains(']') => (n, Some(p)),
        _ => (h.as_str(), None),
    };
    names.iter().any(|n| n == name) && p.is_none_or(|p| p == port.to_string())
}

enum Stream {
    Plain(TcpStream),
    Tls(Box<ServerConnection>, TcpStream),
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Stream::Plain(s) | Stream::Tls(_, s) => s,
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Tls(c, s) => rustls::Stream::new(c.as_mut(), s).read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Tls(c, s) => rustls::Stream::new(c.as_mut(), s).write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(c, s) => rustls::Stream::new(c.as_mut(), s).flush(),
        }
    }
}

enum Got {
    Bytes,
    /// Closed, failed, stopped or given way.
    Gone,
    /// The deadline passed.
    Late,
}

enum Next {
    KeepAlive,
    Close,
}

struct Conn {
    srv: Arc<Server>,
    slot: Arc<Slot>,
    s: Stream,
    peer: SocketAddr,
    port: u16,
    buf: Vec<u8>,
    chunk: Vec<u8>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        if let Stream::Tls(c, s) = &mut self.s
            && !c.is_handshaking()
        {
            c.send_close_notify();
            let r = s.set_write_timeout(Some(LINGER)).and_then(|_| c.write_tls(s).map(drop));
            self.said(r, "TLS close_notify");
        }
        let r = self.s.tcp().shutdown(Shutdown::Both);
        self.said(r, "shutdown");
        self.srv.remove(&self.slot);
    }
}

pub(crate) fn run(srv: Arc<Server>, slot: Arc<Slot>, tcp: TcpStream, peer: SocketAddr) {
    let port = match tcp.local_addr() {
        Ok(a) => a.port(),
        Err(e) => {
            srv.notes.say("conn.failed", || format!("{peer}: no local address: {e}"));
            srv.remove(&slot);
            return;
        }
    };
    let s = match &srv.tls {
        None => Stream::Plain(tcp),
        Some(cfg) => match ServerConnection::new(cfg.clone()) {
            Ok(c) => Stream::Tls(Box::new(c), tcp),
            Err(e) => {
                srv.notes.say("tls.failed", || format!("no TLS state for {peer}: {e}; closed it"));
                srv.remove(&slot);
                return;
            }
        },
    };
    let mut c = Conn { srv, slot, s, peer, port, buf: Vec::new(), chunk: vec![0; READ_CHUNK] };
    if c.handshake() {
        c.serve();
    }
}

impl Conn {
    /// An error of a step that ends the connection anyway: a peer that went is no news, the rest is said.
    fn said(&self, r: io::Result<()>, what: &str) {
        if let Err(e) = r
            && !peer_gone(&e)
        {
            let peer = self.peer;
            self.srv.notes.say("conn.failed", || format!("{what} with {peer}: {e}"));
        }
    }

    fn gone(&self) -> bool {
        self.srv.stopping() || self.slot.evicted()
    }

    /// Socket timeouts for the next step: what is left until `until`, at most a slice.
    fn arm(&self, until: Instant) -> Option<()> {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        let t = Some(left.min(SLICE));
        // Linux refuses these only for a zero value (excluded above) or a closed descriptor: the connection ends.
        match self.s.tcp().set_read_timeout(t).and_then(|_| self.s.tcp().set_write_timeout(t)) {
            Ok(()) => Some(()),
            Err(e) => {
                self.said(Err(e), "setting the socket's wait");
                None
            }
        }
    }

    fn read_some(&mut self, until: Instant) -> Got {
        loop {
            if self.gone() {
                return Got::Gone;
            }
            if self.arm(until).is_none() {
                return if Instant::now() >= until { Got::Late } else { Got::Gone };
            }
            match self.s.read(&mut self.chunk) {
                Ok(0) => return Got::Gone,
                Ok(n) => {
                    self.buf.extend_from_slice(&self.chunk[..n]);
                    return Got::Bytes;
                }
                Err(e) if waiting(&e) => {}
                Err(e) => {
                    self.said(Err(e), "reading");
                    return Got::Gone;
                }
            }
        }
    }

    /// The TLS handshake within `Limits::request` of the accept. A first byte that opens no handshake (plain
    /// HTTP to a TLS listener) or a failed handshake closes the connection without a word.
    fn handshake(&mut self) -> bool {
        if !matches!(self.s, Stream::Tls(..)) {
            return true;
        }
        let until = Instant::now() + self.srv.limits.request;
        let mut first = [0u8; 1];
        loop {
            if self.gone() || self.arm(until).is_none() {
                return false;
            }
            match self.s.tcp().peek(&mut first) {
                Ok(0) => return false,
                Ok(_) => break,
                Err(e) if waiting(&e) => {}
                Err(e) => {
                    self.said(Err(e), "waiting for the handshake");
                    return false;
                }
            }
        }
        let peer = self.peer;
        if first[0] != TLS_HANDSHAKE {
            self.srv.notes.say("tls.refused", || format!("{peer}: no TLS handshake (plain HTTP to the TLS listener)"));
            self.linger(64 << 10, LINGER);
            return false;
        }
        loop {
            let Stream::Tls(c, _) = &self.s else { return false };
            if !c.is_handshaking() {
                return true;
            }
            if self.srv.stopping() || self.slot.evicted() || self.arm(until).is_none() {
                return false;
            }
            let Stream::Tls(c, s) = &mut self.s else { return false };
            match c.complete_io(s) {
                Ok(_) => {}
                Err(e) if waiting(&e) => {}
                Err(e) => {
                    self.srv.notes.say("tls.refused", || format!("{peer}: TLS handshake failed: {e}"));
                    self.linger(64 << 10, LINGER);
                    return false;
                }
            }
        }
    }

    fn serve(&mut self) {
        let mut idle_since = Instant::now();
        let mut first = true;
        loop {
            let skip = empty_lines(&self.buf);
            self.buf.drain(..skip);
            if self.buf.is_empty() {
                if !first && !self.slot.enter(IDLE, Some(self.srv.now_ns())) {
                    return;
                }
                match self.read_some(idle_since + self.srv.limits.idle) {
                    Got::Bytes => continue,
                    Got::Gone | Got::Late => return,
                }
            }
            first = false;
            let until = Instant::now() + self.srv.limits.request;
            if !self.slot.enter(HEAD, Some(self.srv.now_ns())) {
                return;
            }
            let end = loop {
                match head_end(&self.buf, 0) {
                    Some(e) if e <= self.srv.limits.head => break e,
                    Some(_) => return self.refuse(Answer::refusal(431)),
                    None if self.buf.len() > self.srv.limits.head => return self.refuse(Answer::refusal(431)),
                    None => {}
                }
                match self.read_some(until) {
                    Got::Bytes => {}
                    Got::Gone => return,
                    Got::Late => return self.refuse(Answer::refusal(408)),
                }
            };
            if !self.slot.enter(BUSY, None) {
                return;
            }
            match self.request(end, until) {
                Next::KeepAlive => idle_since = Instant::now(),
                Next::Close => return,
            }
        }
    }

    /// Answers a refusal and closes after reading away what the client still sends, briefly.
    fn refuse(&mut self, a: Answer) {
        self.refuse_as(a, false);
    }

    /// `refuse` with only the head of `a` for a HEAD request.
    fn refuse_as(&mut self, a: Answer, head_only: bool) {
        if self.send(&a, head_only, true) {
            self.linger(64 << 10, LINGER);
        }
    }

    /// Reads and drops up to `max` bytes for at most `time`, whatever stops it first.
    fn linger(&mut self, max: usize, time: Duration) {
        let until = Instant::now() + time;
        let mut left = max;
        let mut chunk = [0u8; 4096];
        while left > 0 && self.arm(until).is_some() {
            let want = left.min(chunk.len());
            match self.s.tcp().read(&mut chunk[..want]) {
                Ok(0) => return,
                Ok(n) => left -= n,
                Err(e) if waiting(&e) => {}
                // Reading away is best effort by its nature: a reset or a failure ends it, and the close follows.
                Err(_) => return,
            }
        }
    }

    /// One request whose head ends at `end`: the checks in the crate's order, the body, the answer.
    fn request(&mut self, end: usize, until: Instant) -> Next {
        let head = self.buf[..end].to_vec();
        self.buf.drain(..end);
        let Some(r) = mcp_wire::http::request(&head) else { return self.refused(Answer::refusal(400)) };
        fn text(b: &[u8]) -> Option<&str> {
            std::str::from_utf8(b).ok()
        }
        let fields: Option<Vec<(&str, &str)>> = r.fields.iter().map(|(k, v)| Some((text(k)?, text(v)?))).collect();
        let (Some(method), Some(target), Some(fields)) = (text(r.method), text(r.target), fields) else { return self.refused(Answer::refusal(400)) };
        let http10 = match r.version {
            Some(b"HTTP/1.1") => false,
            Some(b"HTTP/1.0") => true,
            _ => return self.refused(Answer::refusal(400)),
        };
        if !target.starts_with('/') {
            return self.refused(Answer::refusal(400));
        }
        let named = |name: &'static str| fields.iter().filter(move |(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| *v);
        if named("origin").any(|o| !self.srv.origins.iter().any(|ok| ok.eq_ignore_ascii_case(o))) {
            return self.refused(Answer::refusal(403));
        }
        let hosts: Vec<&str> = named("host").collect();
        if hosts.is_empty() || !hosts.iter().all(|h| host_ok(h, self.port, &self.srv.hosts)) {
            return self.refused(Answer::refusal(403));
        }
        if let Some(check) = &self.srv.bearer {
            let auth: Vec<&str> = named("authorization").collect();
            if !(auth.len() == 1 && bearer(auth[0].as_bytes()).is_some_and(|t| check(t))) {
                return self.refused(Answer::refusal(401));
            }
        }
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let srv = self.srv.clone();
        if let Some(guard) = &srv.guard
            && let Some(a) = guard(&Request { method, path, query, peer: self.peer, body: &[], fields: &fields })
        {
            self.refuse_as(a, method == "HEAD");
            return Next::Close;
        }
        let route = match srv.find(method, path) {
            Found::Route(r) => r,
            Found::NoPath => return self.refused(Answer::refusal(404)),
            Found::NoMethod(allow) => return self.refused(Answer::refusal(405).header("Allow", &allow)),
        };
        let len = match self.length(method, &fields) {
            Ok(n) => n,
            Err(status) => return self.refused(Answer::refusal(status)),
        };
        let body_max = srv.body_max(route);
        if len > body_max {
            if self.send(&Answer::refusal(413), false, true) {
                self.linger(len.min(16 * body_max), DRAIN);
            }
            return Next::Close;
        }
        let expects: Vec<&str> = named("expect").collect();
        if expects.iter().any(|e| !e.eq_ignore_ascii_case("100-continue")) {
            return self.refused(Answer::refusal(417));
        }
        if !expects.is_empty() && len > self.buf.len() && !self.write_until(b"HTTP/1.1 100 Continue\r\n\r\n", until) {
            return Next::Close;
        }
        while self.buf.len() < len {
            match self.read_some(until) {
                Got::Bytes => {}
                Got::Gone => return Next::Close,
                Got::Late => return self.refused(Answer::refusal(408)),
            }
        }
        let body: Vec<u8> = self.buf.drain(..len).collect();
        let req = Request { method, path, query, peer: self.peer, body: &body, fields: &fields };
        let a = srv.answer(route, &req);
        let close = a.close || http10 || named("connection").any(|v| says_close(v.as_bytes())) || self.srv.stopping();
        if self.send(&a, method == "HEAD", close) && !close { Next::KeepAlive } else { Next::Close }
    }

    fn refused(&mut self, a: Answer) -> Next {
        self.refuse(a);
        Next::Close
    }

    /// The body's length: one Content-Length of digits; none for a method without a body. Err: the status.
    fn length(&self, method: &str, fields: &[(&str, &str)]) -> Result<usize, u16> {
        if fields.iter().any(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding")) {
            return Err(411);
        }
        let mut lens = fields.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).map(|(_, v)| *v);
        let (Some(v), None) = (lens.next(), lens.next()) else {
            // None at all, or two (even equal ones: RFC 9112 6.3 lets a server refuse them).
            return if fields.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-length")) {
                Err(400)
            } else if matches!(method, "POST" | "PUT" | "PATCH") {
                Err(411)
            } else {
                Ok(0)
            };
        };
        if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
            return Err(400);
        }
        // Digits beyond usize only count as too big.
        Ok(v.parse().unwrap_or(usize::MAX))
    }

    /// Sends `a` (only its head for HEAD); false when it did not go out whole.
    fn send(&mut self, a: &Answer, head_only: bool, close: bool) -> bool {
        let Some(head) = a.head(close) else {
            let status = a.status;
            self.srv.notes.say("answer.bad_header", || format!("a {status} answer with a line break in a header; answered 500"));
            let ok = Answer::refusal(500).head(true).expect("a refusal's own headers are clean");
            let until = Instant::now() + self.srv.limits.answer(0);
            self.write_until(&ok, until);
            return false;
        };
        let body = if head_only { &[][..] } else { &a.body[..] };
        let until = Instant::now() + self.srv.limits.answer(head.len() + body.len());
        self.write_until(&head, until) && self.write_until(body, until)
    }

    /// Writes all of `data` by `until` (a client that does not take the answer is not waited for longer).
    fn write_until(&mut self, data: &[u8], until: Instant) -> bool {
        let mut off = 0;
        while off < data.len() || matches!(&self.s, Stream::Tls(c, _) if c.wants_write()) {
            if self.arm(until).is_none() {
                // Before the deadline `arm` failed and said so itself.
                if Instant::now() >= until {
                    let peer = self.peer;
                    self.srv.notes.say("reply.late", || format!("{peer} did not take the answer in time; closed"));
                }
                return false;
            }
            let r = if off < data.len() { self.s.write(&data[off..]).map(|n| off += n) } else { self.s.flush() };
            match r {
                Ok(()) => {}
                Err(e) if waiting(&e) => {}
                Err(e) => {
                    self.said(Err(e), "answering");
                    return false;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::host_ok;

    /// `Host` must name one of the server's names with its port or none (ctxd's loopback names here); another
    /// name, port or a suffix trick is refused. Without it a DNS-rebound page could reach the listener.
    #[test]
    fn only_loopback_hosts() {
        let names: Vec<String> = ["127.0.0.1", "localhost", "[::1]"].iter().map(|s| s.to_string()).collect();
        for h in ["localhost", "127.0.0.1:29510", "LocalHost:29510", "[::1]:29510", "[::1]"] {
            assert!(host_ok(h, 29510, &names), "{h}");
        }
        for h in ["evil.example", "evil.example:29510", "127.0.0.1:80", "localhost.evil.example", "192.168.1.5:29510", ""] {
            assert!(!host_ok(h, 29510, &names), "{h}");
        }
    }
}

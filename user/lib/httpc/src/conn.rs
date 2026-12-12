//! One connection: name lookup, TCP connect (the caller's addresses in turn, sharing one connect time), the TLS
//! handshake, and reads and writes. The socket wakes every [`TICK`], so a wait ends at the deadline, after the
//! longest silence, or when the caller cancels (Esc in the chat), whatever the other side does.

use crate::{Ctl, NetError, Url, tls};
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(150);
/// The connect phase of a caller without a number of its own (assist): a host that does not answer the connect,
/// or a name server that does not answer the lookup, is given up after this long (Linux gives up on an unanswered
/// SYN only after about two minutes), so the caller can try another address or provider in time.
pub const CONNECT: Duration = Duration::from_secs(10);

enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

/// An open connection with the limits it was opened under (they hold for every read and write on it).
pub struct Conn<'a> {
    s: Stream,
    ctl: Ctl<'a>,
    nodelay: Option<String>,
    /// The TLS peer closed without close_notify (`Response::read_all_to_close` may take that as the end).
    ragged: bool,
}

fn waiting(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted)
}

/// Err when the caller's patience is over: cancelled, past the deadline, or silent since `since` for `idle`.
fn check(ctl: &Ctl, since: Instant) -> Result<(), NetError> {
    if (ctl.cancel)() {
        return Err(NetError::Cancelled);
    }
    let now = Instant::now();
    if ctl.deadline.is_some_and(|d| now >= d) {
        return Err(NetError::Timeout);
    }
    if ctl.idle.is_some_and(|i| now.duration_since(since) >= i) {
        return Err(NetError::Silent);
    }
    Ok(())
}

/// A TLS error inside an io::Error: the clock's apart from the rest.
pub fn tls_error(e: &io::Error) -> Option<NetError> {
    let te = e.get_ref()?.downcast_ref::<rustls::Error>()?;
    Some(if tls::is_time_error(te) { NetError::Clock(te.to_string()) } else { NetError::Tls(te.to_string()) })
}

/// The addresses of the URL's host. The system's lookup cannot be interrupted, so it runs on a thread of its
/// own and this side waits in [`TICK`] steps: cancel and the deadline end the wait, and a name server that stays
/// silent for `connect` is given up like a host that does not answer the connect. A thread left behind ends with
/// the resolver's own timeout.
pub fn resolve(url: &Url, connect: Duration, ctl: &Ctl) -> Result<Vec<SocketAddr>, NetError> {
    if let Ok(ip) = url.host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, url.port)]);
    }
    let start = Instant::now();
    check(ctl, start)?;
    let (tx, rx) = mpsc::channel();
    let name = (url.host.clone(), url.port);
    std::thread::Builder::new()
        .name("httpc-lookup".into())
        .spawn(move || {
            let found = (name.0.as_str(), name.1).to_socket_addrs().map(|a| a.collect::<Vec<_>>()).map_err(|e| e.to_string());
            // No receiver: the caller gave up waiting and said why.
            let _ = tx.send(found);
        })
        .map_err(|e| NetError::Dns(format!("{}: {e}", url.host)))?;
    loop {
        match rx.recv_timeout(TICK) {
            Ok(Ok(addrs)) if !addrs.is_empty() => return Ok(addrs),
            Ok(Ok(_)) => return Err(NetError::Dns(format!("{} has no address", url.host))),
            Ok(Err(e)) => return Err(NetError::Dns(format!("cannot resolve {}: {e}", url.host))),
            Err(RecvTimeoutError::Disconnected) => return Err(NetError::Dns(format!("{}: the lookup ended without an answer", url.host))),
            Err(RecvTimeoutError::Timeout) => {
                check(ctl, Instant::now())?;
                if start.elapsed() >= connect {
                    return Err(NetError::Dns(format!("{}: no answer from the name server", url.host)));
                }
            }
        }
    }
}

impl<'a> Conn<'a> {
    /// Connects to the first of `addrs` that answers (the caller resolved and checked them; nothing else is
    /// tried) and, for https, completes the handshake with `tls`. `connect` bounds the connect phase: every
    /// address gets an even share of what is left (at least 1 s or the rest), so a host with several dead
    /// addresses still gives up after about `connect`.
    pub fn open(url: &Url, addrs: &[SocketAddr], tls: Option<&Arc<ClientConfig>>, connect: Duration, ctl: Ctl<'a>) -> Result<Conn<'a>, NetError> {
        let start = Instant::now();
        let end = start + connect;
        let mut last = NetError::Connect(format!("{}: nothing to connect to", url.host));
        let mut tcp = None;
        for (i, a) in addrs.iter().enumerate() {
            check(&ctl, Instant::now())?;
            let now = Instant::now();
            let left = ctl.deadline.map_or(end, |d| d.min(end)).saturating_duration_since(now);
            if left.is_zero() {
                break;
            }
            let share = (left / u32::try_from(addrs.len() - i).unwrap_or(u32::MAX)).max(left.min(Duration::from_secs(1)));
            match TcpStream::connect_timeout(a, share) {
                Ok(s) => {
                    tcp = Some(s);
                    break;
                }
                Err(e) if waiting(&e) => last = NetError::NoAnswer(format!("connect to {a}: no answer within {} s", connect.as_secs())),
                Err(e) => last = NetError::Connect(format!("connect to {a}: {e}")),
            }
        }
        let Some(tcp) = tcp else {
            check(&ctl, Instant::now())?;
            return Err(last);
        };
        let set = tcp.set_read_timeout(Some(TICK)).and_then(|_| tcp.set_write_timeout(Some(TICK)));
        set.map_err(|e| NetError::Connect(format!("socket timeouts: {e}")))?;
        // Only the speed of small writes depends on it: the caller reports it.
        let nodelay = tcp.set_nodelay(true).err().map(|e| e.to_string());
        if !url.https {
            return Ok(Conn { s: Stream::Plain(tcp), ctl, nodelay, ragged: false });
        }
        let cfg = tls.ok_or_else(|| NetError::Tls(format!("{}: an https address and no TLS setup", url.host)))?;
        let name = tls::server_name(&url.host).map_err(NetError::Tls)?;
        let conn = ClientConnection::new(cfg.clone(), name).map_err(|e| NetError::Tls(format!("TLS setup: {e}")))?;
        let mut s = StreamOwned::new(conn, tcp);
        let mut since = Instant::now();
        while s.conn.is_handshaking() {
            check(&ctl, since)?;
            match s.conn.complete_io(&mut s.sock) {
                Ok((0, 0)) => {}
                Ok(_) => since = Instant::now(),
                Err(e) if waiting(&e) => {}
                Err(e) => return Err(tls_error(&e).unwrap_or_else(|| NetError::Tls(format!("connection lost during the TLS handshake: {e}")))),
            }
        }
        Ok(Conn { s: Stream::Tls(Box::new(s)), ctl, nodelay, ragged: false })
    }

    /// Why TCP_NODELAY could not be set, for the caller's report (the connection works without it).
    pub fn nodelay_failed(&self) -> Option<&str> {
        self.nodelay.as_deref()
    }

    pub(crate) fn budget(&self) -> usize {
        self.ctl.budget
    }

    /// The whole request. A peer that takes nothing for `idle`, the deadline and cancel end it.
    pub fn write_all(&mut self, data: &[u8]) -> Result<(), NetError> {
        let mut off = 0;
        let mut since = Instant::now();
        loop {
            check(&self.ctl, since)?;
            let step = match &mut self.s {
                Stream::Plain(_) if off == data.len() => return Ok(()),
                Stream::Plain(s) => s.write(&data[off..]).map(|n| {
                    off += n;
                    n
                }),
                Stream::Tls(t) => {
                    if off < data.len() {
                        off += t.conn.writer().write(&data[off..]).map_err(|e| NetError::Send(e.to_string()))?;
                    }
                    if !t.conn.wants_write() {
                        if off == data.len() {
                            return Ok(());
                        }
                        continue;
                    }
                    t.conn.write_tls(&mut t.sock)
                }
            };
            match step {
                Ok(0) => return Err(NetError::Send("the connection closed".into())),
                Ok(_) => since = Instant::now(),
                Err(e) if waiting(&e) => {}
                Err(e) => return Err(tls_error(&e).unwrap_or_else(|| NetError::Send(e.to_string()))),
            }
        }
    }

    /// Some bytes, or 0 when the other side closed (over TLS only with close_notify: a TLS peer that just goes
    /// may have cut the answer, and an answer framed by the close would end unnoticed).
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
        let since = Instant::now();
        loop {
            check(&self.ctl, since)?;
            let r = match &mut self.s {
                Stream::Plain(s) => s.read(buf),
                Stream::Tls(s) => s.read(buf),
            };
            match r {
                Ok(n) => return Ok(n),
                Err(e) if waiting(&e) => {}
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => {
                    self.ragged = true;
                    return Err(NetError::Cut(format!("the server closed the connection without TLS close_notify: {e}")));
                }
                Err(e) => return Err(tls_error(&e).unwrap_or_else(|| NetError::Cut(e.to_string()))),
            }
        }
    }
}

impl Conn<'_> {
    /// Whether the TLS peer closed without close_notify.
    pub fn closed_without_notify(&self) -> bool {
        self.ragged
    }
}

impl Read for Conn<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Conn::read(self, buf).map_err(NetError::into_io)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An address needs no lookup, and a lookup ends with the caller's patience (cancel, a passed deadline)
    /// before it starts; without it Esc could not end a hanging name server.
    #[test]
    fn an_address_needs_no_lookup_and_a_lookup_ends_with_the_callers_patience() {
        let no = || false;
        let yes = || true;
        let soon = Some(Instant::now() + Duration::from_secs(5));
        let patient = Ctl { deadline: soon, idle: None, budget: 1 << 20, cancel: &no };
        let c = Duration::from_secs(10);
        let v4 = Url::parse("http://192.168.100.20:8080/v1").unwrap();
        assert_eq!(resolve(&v4, c, &patient), Ok(vec!["192.168.100.20:8080".parse().unwrap()]));
        let v6 = Url::parse("https://[fd00::1]:11434").unwrap();
        assert_eq!(resolve(&v6, c, &patient), Ok(vec!["[fd00::1]:11434".parse().unwrap()]));
        let name = Url::parse("https://provider.invalid/v1").unwrap();
        let cancelled = Ctl { deadline: soon, idle: None, budget: 1 << 20, cancel: &yes };
        assert_eq!(resolve(&name, c, &cancelled), Err(NetError::Cancelled));
        let late = Ctl { deadline: Some(Instant::now()), idle: None, budget: 1 << 20, cancel: &no };
        assert_eq!(resolve(&name, c, &late), Err(NetError::Timeout));
    }
}

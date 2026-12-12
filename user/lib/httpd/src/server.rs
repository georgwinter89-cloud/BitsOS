//! The server: what the caller sets up (names, origins, token, routes, TLS), the accept loop with its admission
//! (private peers only, at most `Limits::conns`, the idlest gives way), and the connections' places (`Slot`).

use crate::answer::{Answer, Static};
use crate::conn;
use crate::limits::Limits;
use crate::notes::Notes;
use mcp_wire::slot::{EVICTED, HEAD, IDLE, NEW};
use rustls::ServerConfig;
use std::io::{ErrorKind, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub type Handler = Box<dyn Fn(&Request) -> Answer + Send + Sync>;
pub type Guard = Box<dyn Fn(&Request) -> Option<Answer> + Send + Sync>;

enum Serve {
    Handler(Handler),
    Static(Static),
}

pub(crate) struct Route {
    method: String,
    path: String,
    serve: Serve,
    /// Its own body limit instead of `Limits::body`.
    body: Option<usize>,
}

pub(crate) enum Found<'a> {
    Route(&'a Route),
    /// The path exists, not with this method: the methods it has, for `Allow`.
    NoMethod(String),
    NoPath,
}

/// One request as a handler sees it.
pub struct Request<'a> {
    pub method: &'a str,
    /// The target's path, byte for byte as sent.
    pub path: &'a str,
    /// What follows the '?', or "".
    pub query: &'a str,
    pub peer: SocketAddr,
    pub body: &'a [u8],
    pub(crate) fields: &'a [(&'a str, &'a str)],
}

impl<'a> Request<'a> {
    /// The first header of that name (any case).
    pub fn header(&self, name: &str) -> Option<&'a str> {
        self.headers_named(name).next()
    }

    pub fn headers_named<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'a str> + 's {
        self.fields.iter().filter(move |(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| *v)
    }
}

/// A connection's place: its state (`mcp_wire::slot`) and since when it is in it, in ns since the server began.
pub(crate) struct Slot {
    pub peer: SocketAddr,
    pub accepted_ns: u64,
    pub last_ns: AtomicU64,
    pub state: AtomicU8,
}

impl Slot {
    pub fn enter(&self, to: u8, now: Option<u64>) -> bool {
        mcp_wire::slot::enter(&self.state, &self.last_ns, to, now)
    }

    pub fn evicted(&self) -> bool {
        self.state.load(Ordering::Acquire) == EVICTED
    }
}

pub struct Server {
    pub(crate) limits: Limits,
    /// Lower case.
    pub(crate) hosts: Vec<String>,
    pub(crate) origins: Vec<String>,
    pub(crate) bearer: Option<Box<dyn Fn(&[u8]) -> bool + Send + Sync>>,
    pub(crate) guard: Option<Guard>,
    routes: Vec<Route>,
    pub(crate) tls: Option<Arc<ServerConfig>>,
    pub(crate) notes: Notes,
    slots: Mutex<Vec<Arc<Slot>>>,
    stop: AtomicBool,
    local: Mutex<Option<SocketAddr>>,
    epoch: Instant,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A connection thread that panicked left the list whole (pushes and retains are single steps).
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Server {
    /// A server that answers only requests whose `Host` is one of `hosts` (with the listener's port or none),
    /// and tells `notes` what it refused or what failed (a stable name, then the words).
    pub fn new(limits: Limits, hosts: &[&str], notes: impl Fn(&'static str, &str) + Send + Sync + 'static) -> Server {
        Server {
            limits,
            hosts: hosts.iter().map(|h| h.to_ascii_lowercase()).collect(),
            origins: Vec::new(),
            bearer: None,
            guard: None,
            routes: Vec::new(),
            tls: None,
            notes: Notes::new(Box::new(notes)),
            slots: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
            local: Mutex::new(None),
            epoch: Instant::now(),
        }
    }

    /// The `Origin` values a request may carry (a page of this server's own). Without any, every request that
    /// names an origin (a browser page) is refused.
    pub fn origins(mut self, origins: &[&str]) -> Server {
        self.origins = origins.iter().map(|o| o.to_string()).collect();
        self
    }

    /// Every request needs `Authorization: Bearer <token>` that `check` accepts (see `same_token`).
    pub fn bearer(mut self, check: impl Fn(&[u8]) -> bool + Send + Sync + 'static) -> Server {
        self.bearer = Some(Box::new(check));
        self
    }

    /// `check` sees every request after the bearer check, before its route is looked up and before its body is
    /// read (`Request::body` is empty there). An answer from it goes out instead, and the connection closes; None
    /// lets the request on. So a caller's own admission (a cookie) refuses a stranger at the head, on a path
    /// without a route too, and no stranger's body is ever held.
    pub fn guard(mut self, check: impl Fn(&Request) -> Option<Answer> + Send + Sync + 'static) -> Server {
        self.guard = Some(Box::new(check));
        self
    }

    /// `handler` answers `method` on exactly `path` (a GET route answers HEAD too).
    pub fn route(self, method: &str, path: &str, handler: impl Fn(&Request) -> Answer + Send + Sync + 'static) -> Server {
        self.add(method, path, None, Serve::Handler(Box::new(handler)))
    }

    /// `route` with a body limit of its own instead of `Limits::body`: one large upload does not raise the limit
    /// of every other route.
    pub fn route_limited(self, method: &str, path: &str, body: usize, handler: impl Fn(&Request) -> Answer + Send + Sync + 'static) -> Server {
        self.add(method, path, Some(body), Serve::Handler(Box::new(handler)))
    }

    fn add(mut self, method: &str, path: &str, body: Option<usize>, serve: Serve) -> Server {
        self.routes.push(Route { method: method.to_string(), path: path.to_string(), serve, body });
        self
    }

    /// GET (and HEAD) of `path` answers `bytes` with a strong ETag; `If-None-Match` with it answers 304.
    pub fn statics(self, path: &str, content_type: &str, bytes: Vec<u8>) -> Server {
        self.add("GET", path, None, Serve::Static(Static::new(content_type, bytes)))
    }

    /// TLS on every connection with this certificate chain and key (PEM); plain HTTP is then refused.
    pub fn tls(mut self, chain_pem: &[u8], key_pem: &[u8]) -> Result<Server, String> {
        self.tls = Some(crate::tls::config(chain_pem, key_pem)?);
        Ok(self)
    }

    pub(crate) fn find(&self, method: &str, path: &str) -> Found<'_> {
        let mut allow = Vec::new();
        for r in self.routes.iter().filter(|r| r.path == path) {
            if r.method == method || (method == "HEAD" && r.method == "GET") {
                return Found::Route(r);
            }
            allow.push(r.method.as_str());
            if r.method == "GET" {
                allow.push("HEAD");
            }
        }
        if allow.is_empty() { Found::NoPath } else { Found::NoMethod(allow.join(", ")) }
    }

    /// The largest body `route` takes.
    pub(crate) fn body_max(&self, route: &Route) -> usize {
        route.body.unwrap_or(self.limits.body)
    }

    pub(crate) fn answer(&self, route: &Route, r: &Request) -> Answer {
        match &route.serve {
            Serve::Handler(h) => h(r),
            Serve::Static(s) => s.answer(r),
        }
    }

    pub(crate) fn now_ns(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub(crate) fn remove(&self, slot: &Arc<Slot>) {
        lock(&self.slots).retain(|s| !Arc::ptr_eq(s, slot));
    }

    /// Connections open now (those given way and still closing not counted).
    pub fn connections(&self) -> usize {
        lock(&self.slots).iter().filter(|s| !s.evicted()).count()
    }

    /// Ends the accept loop and, within a slice, every connection's wait.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(a) = *lock(&self.local)
            // Wakes the blocking accept; without it the loop ends at the next connection.
            && let Err(e) = TcpStream::connect_timeout(&a, Duration::from_millis(200))
        {
            self.notes.say("stop.wake_failed", || format!("waking the accept at {a}: {e}; it ends at the next connection"));
        }
    }

    /// Serves `listener` until `stop`.
    pub fn serve(self: &Arc<Server>, listener: TcpListener) {
        match listener.local_addr() {
            Ok(mut a) => {
                if a.ip().is_unspecified() {
                    a.set_ip(if a.is_ipv4() { IpAddr::V4(Ipv4Addr::LOCALHOST) } else { IpAddr::V6(Ipv6Addr::LOCALHOST) });
                }
                *lock(&self.local) = Some(a);
            }
            Err(e) => self.notes.say("listener.no_address", || format!("the listener has no address ({e}); stop ends the accept at the next connection")),
        }
        while !self.stopping() {
            match listener.accept() {
                Ok((s, peer)) => {
                    if self.stopping() {
                        break;
                    }
                    self.admit(s, peer);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => {
                    self.notes.say("accept.failed", || format!("accept: {e}; retrying in 50 ms"));
                    // Out of descriptors or memory: the next try comes after a pause, not in a busy loop.
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    /// The connection that gives way first: idle ones, then new silent ones and heads still coming after `first`,
    /// the longest in their state first.
    fn idlest(&self, now: u64) -> Option<(Arc<Slot>, u8)> {
        let first = u64::try_from(self.limits.first.as_nanos()).unwrap_or(u64::MAX);
        lock(&self.slots)
            .iter()
            .filter_map(|s| {
                let st = s.state.load(Ordering::Acquire);
                let since = s.last_ns.load(Ordering::Acquire);
                let rank = match st {
                    IDLE => 0,
                    NEW if now.saturating_sub(s.accepted_ns) >= first => 0,
                    HEAD if now.saturating_sub(since) >= first => 1,
                    _ => return None,
                };
                Some(((rank, since), s.clone(), st))
            })
            .min_by_key(|(key, _, _)| *key)
            .map(|(_, s, st)| (s, st))
    }

    fn admit(self: &Arc<Server>, s: TcpStream, peer: SocketAddr) {
        if !httpc::is_private(peer.ip()) {
            self.notes.say("peer.refused", || format!("refused {peer}: not a private address"));
            if let Err(e) = s.shutdown(Shutdown::Both) {
                self.notes.say("shutdown.failed", || format!("shutdown to {peer}: {e}"));
            }
            return;
        }
        let since = Instant::now();
        while self.connections() >= self.limits.conns {
            if let Some((v, from)) = self.idlest(self.now_ns()) {
                if v.state.compare_exchange(from, EVICTED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    self.notes.say("conn.evicted", || format!("{} gave way to {peer}", v.peer));
                }
                continue;
            }
            if since.elapsed() >= self.limits.full || self.stopping() {
                self.notes.say("conn.full", || format!("full: no connection could give way; {peer} answered 503"));
                self.busy(s, peer);
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let now = self.now_ns();
        let slot = Arc::new(Slot { peer, accepted_ns: now, last_ns: AtomicU64::new(now), state: AtomicU8::new(NEW) });
        lock(&self.slots).push(slot.clone());
        let (srv, cslot) = (self.clone(), slot.clone());
        let spawned = std::thread::Builder::new().name("httpd-conn".into()).spawn(move || conn::run(srv, cslot, s, peer));
        if let Err(e) = spawned {
            self.remove(&slot);
            self.notes.say("thread.failed", || format!("no thread for {peer}: {e}; closed it"));
        }
    }

    /// 503 to a connection that found no place. It said nothing yet (it waited for its place), so the answer goes
    /// out at once and nothing is left unread to turn the close into a reset.
    fn busy(&self, mut s: TcpStream, peer: SocketAddr) {
        let head = Answer::refusal(503).head(true).expect("a refusal's own headers are clean");
        let sent = s.set_write_timeout(Some(Duration::from_millis(100))).and_then(|_| s.write_all(&head)).and_then(|_| s.shutdown(Shutdown::Both));
        if let Err(e) = sent
            && !conn::peer_gone(&e)
        {
            self.notes.say("reply.failed", || format!("503 to {peer}: {e}"));
        }
    }
}

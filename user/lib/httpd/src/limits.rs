//! The numbers a server holds every connection to. The defaults are bitsmcp's listener's (V1's), the only measured
//! set in the tree; the connection count and the body size are each caller's own.

use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Limits {
    /// Connections open at once (at least 1).
    pub conns: usize,
    /// The largest request head (request line and headers).
    pub head: usize,
    /// The largest request body, where the route has no limit of its own (`Server::route_limited`).
    pub body: usize,
    /// Between two requests on one connection, and from the accept to the first byte.
    pub idle: Duration,
    /// For one request from its first byte to its last (a slow sender ends here: 408), and for a TLS handshake
    /// from the accept.
    pub request: Duration,
    /// A new silent connection, or one whose head is still coming, may give way to a new one after this.
    pub first: Duration,
    /// A full server that cannot make any connection give way answers a new one 503 after this.
    pub full: Duration,
}

impl Limits {
    pub fn new(conns: usize, body: usize) -> Limits {
        Limits {
            conns: conns.max(1),
            head: mcp_wire::http::HEAD_MAX,
            body,
            idle: Duration::from_secs(60),
            request: Duration::from_secs(10),
            first: Duration::from_secs(1),
            full: Duration::from_secs(2),
        }
    }

    /// How long an answer of `len` bytes may take to go out: 10 s and 1 s per 64 KB (bitsmcp's rule).
    pub(crate) fn answer(&self, len: usize) -> Duration {
        Duration::from_secs(10) + Duration::from_secs((len / (64 << 10)) as u64)
    }
}

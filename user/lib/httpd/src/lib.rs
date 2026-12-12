//! The one HTTP/1.1 server of BitsOS's programs (UL-H) on `std::net::TcpListener`, one thread per connection:
//! the request head (split by `mcp_wire::http::request`, the parser bitsmcp's listener uses too), routing by
//! method and exact path, bodies up to the size the caller gives, static bytes with a strong ETag and
//! `If-None-Match`, at most `Limits::conns` connections with deadlines on every wait, private peers only (VP-1:
//! `httpc::is_private`, always), plain HTTP or TLS through rustls with a certificate the caller hands in. ctxd's
//! MCP listener runs on it; bitsmcp keeps its own mutual-TLS listener on the same head parser.
//!
//! Every request passes the same checks in this order, each refusal answered without a body and closed: a
//! malformed head 400, a head past `Limits::head` 431, a target that is not an absolute path 400, an `Origin`
//! the caller did not allow 403 (none allowed: no browser page may call), a `Host` that is not one of the
//! caller's names (with the listener's port or none) 403 against DNS rebinding, a missing or wrong bearer token
//! 401 when the caller wants one (compared in constant time), the caller's guard's own answer when it has one
//! (`Server::guard`, before the route and the body), no route 404, a route without the method 405 with `Allow`,
//! a body without Content-Length or with any Transfer-Encoding 411, a body past the route's own limit
//! (`Server::route_limited`) or else `Limits::body` 413,
//! an `Expect` other than `100-continue` 417, a request not whole within `Limits::request` of its first byte 408.
//! When the server is full, the idlest connection (idle, or new and silent, or with a head still coming after
//! `Limits::first`) gives way; if none can within `Limits::full`, the new one gets 503.
//!
//! What it deliberately does not do, so nobody adds a second server for it: HTTP/2 and HTTP/3, keep-alive for
//! HTTP/1.0 clients, connection pools or keep-alive towards anything (it only answers), compression (bodies go as
//! they are; the callers' pages are small), chunked request bodies (a client sends Content-Length), range
//! requests, path patterns or percent-decoding in routes (a path matches byte for byte, so `..` and `%2e` match
//! nothing), absolute-form targets and `OPTIONS *`, client certificates (bitsmcp's mutual TLS stays there).
#![forbid(unsafe_code)]

mod answer;
mod conn;
mod limits;
mod notes;
mod server;
mod tls;

pub use answer::Answer;
pub use limits::Limits;
pub use mcp_wire::http::same_token;
pub use server::{Request, Server};

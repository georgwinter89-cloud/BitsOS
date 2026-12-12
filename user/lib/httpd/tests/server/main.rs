//! httpd against raw sockets on 127.0.0.1 (port 0: no range to share), and against httpc over TLS: the refusals in
//! their order, routing and static bytes, keep-alive, the connection limit, deadlines. One test binary, so the
//! helpers are shared without copies; the certificates come from httpc's tests (one maker).

#[path = "../../../httpc/tests/client/certs.rs"]
mod certs;
mod common;
mod limits;
mod refusals;
mod routes;
mod tls;

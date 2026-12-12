//! httpc against local servers on 127.0.0.1: what the client does with answers that end, stall, redirect or come
//! over TLS with the right or a wrong certificate, or a pinned one. One test binary, so the helpers are shared without copies.

mod certs;
mod common;
mod pin;
mod plain;
mod tls;

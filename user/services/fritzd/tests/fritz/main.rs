//! fritzd against a fake FRITZ!Box on 127.0.0.1 (the crate fritz-fakebox, also the scenario's partner through
//! examples/fakebox.rs): the login, the pinned certificate, block and free read back, the grant's end, restarts,
//! the box gone and back, the TV found by its MAC, the socket's protocol and its peer rule. One test binary, so
//! the helpers are shared without copies.

mod box_core;
mod box_grant;
mod certs;
mod common;
mod sock;

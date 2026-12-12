//! fritzd (plan/spec/tv-block.md): the service that blocks and frees the TV's internet through the FRITZ!Box's
//! parental control, for the top bar's TV item. It talks only to the box (R9), over TR-064 with a login, HTTPS with
//! the box's certificate pinned, every change read back; a timed free time ends by itself, at shutdown and at the
//! next start.
#![forbid(unsafe_code)]

pub mod actions;
pub mod address;
pub mod core;
pub mod error;
pub mod grant;
pub mod proto;
pub mod run;
pub mod serve;
pub mod settings;
pub mod tr64;
pub mod xml;

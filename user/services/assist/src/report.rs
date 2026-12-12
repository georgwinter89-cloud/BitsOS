//! Reports of the code below the service and the chat (engine, providers, tools, the helper's channel): one
//! line each through svcevents, as `assist serve` writes its own. One `Events` per process, set by the entry
//! point before the first report: the service hands over its own, the chat one that it shows in its transcript
//! (its stderr is the screen). Not set (`--once`, the CLI), the system's: stderr and, where it opens,
//! /dev/kmsg.

use crate::serve::events::{Events, Level, q};
use std::sync::OnceLock;

static EVENTS: OnceLock<Events> = OnceLock::new();

/// The entry point's events; the first call wins (a process has one entry point).
pub fn set(ev: Events) {
    // A second entry point in one process (the tests start several services) keeps the first one's.
    let _ = EVENTS.set(ev);
}

/// One line `assist <name> what=<what> error=<error>`.
pub fn failed(name: &str, what: &str, e: impl std::fmt::Display) {
    let ev = EVENTS.get_or_init(|| Events::system("assist"));
    ev.emit(Level::Warn, name, &format!("what={} error={}", q(what), q(&e.to_string())));
}

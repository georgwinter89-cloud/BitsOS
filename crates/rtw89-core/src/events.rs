//! The warnings and log lines a module keeps for its caller (rule B6): the crate
//! itself never logs, the kernel driver (WL-4) drains them into klog after each
//! call. Not Linux (its rtw89_warn goes straight to the kernel log).
//!
//! A caller that does not drain (or a fault that repeats faster than it drains)
//! must not grow memory without end: past `cap` entries the oldest one goes and
//! is counted, so the log says how many were lost (`dropped`, never reset). The
//! log is the station layer's own (`wifi::events`), one type for both crates.

pub use wifi::events::{EventLog, DEFAULT_EVENT_CAP};

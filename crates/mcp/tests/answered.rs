//! RB-6 CR1 (taken over in MC-4b): `mcp.answered` is registered, and only the gate's `answered` after an `auth`
//! with the token moves it, so a peer without the token cannot make a new generation's kernel confirm its own
//! boot (`kexec::install::confirm` reads it). The gate's unit test `auth_call_install_answered` proves the order
//! (no `answered` without `auth`, one per `auth`); bitsmcp's `status_codes_and_closing` that no refused request
//! sends one and each answer one. Its own test binary: the counter is global.
mod common;
use common::*;

fn answered() -> Option<u64> {
    klog::metrics::snapshot().find(|(n, _)| *n == "mcp.answered").map(|(_, v)| v)
}

/// mcp.answered is registered (the boot confirmation reads it by name). What moves it is proven elsewhere: the
/// gate's `auth_call_install_answered` and bitsmcp's `status_codes_and_closing` (no refusal counts, each answer
/// once).
#[test]
fn answered_is_registered() {
    init();
    assert!(answered().is_some(), "mcp.answered is not registered");
}

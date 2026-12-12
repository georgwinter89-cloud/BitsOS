//! C1: test knobs exist only in the build the tests make (`--features test-knobs`, which the integration
//! tests turn on themselves). The shipped binary reads no `CTXD_TEST_*` variable and has no fake embedder.

pub const ON: bool = cfg!(feature = "test-knobs");

/// A `CTXD_TEST_*` variable, read only in the test build.
pub fn var(name: &str) -> Option<String> {
    if !ON {
        return None;
    }
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// A number knob; one that is set but not a number ends the test build with the reason (a mistyped knob would
/// make a test check something else).
pub fn millis(name: &str) -> Option<u64> {
    var(name).map(|v| v.parse().unwrap_or_else(|_| panic!("{name}={v:?}: not a number")))
}

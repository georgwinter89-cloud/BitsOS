//! W53 FS: `release` gives a visit's count back at once and defers only the last reference (a file dropped
//! during the visit), which must not be dropped inside reclaim.
use super::release;
use crate::mm9_reclaim_tests::file;
use alloc::sync::Arc;

#[test]
fn a_visit_gives_its_count_back_and_only_the_last_reference_is_deferred() {
    let (f, _b) = file(1);
    release(f.inner_arc().clone());
    assert_eq!(Arc::strong_count(f.inner_arc()), 1, "a visit of a live file gives its count back at once");
    let last = f.inner_arc().clone();
    let w = Arc::downgrade(&last);
    drop(f);
    // An open section holds back everything deferred while it is open: no other test's drain can free it here.
    let s = mm_core::grace::enter().expect("a section slot");
    release(last);
    let alive = w.upgrade().is_some();
    drop(s);
    assert!(alive, "the last reference went to the grace queue instead of being dropped inside reclaim");
}

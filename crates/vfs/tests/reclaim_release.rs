//! W53 FS: a reclaim walk over live files leaves nothing in the grace queue (it deferred every visit: 240 000
//! items a second in the MEMCRASH reproduction). Its own test binary: it reads the process-wide queue's count,
//! which the unit tests running beside it would move.
use std::sync::Arc;
use vfs::pagecache::{Backend, CachePage, PageCache};
use vfs::reclaim::Reclaimer;

/// A file whose pages are never read here (a walk over them drops no page, so only the visits could defer).
struct Never;

impl Backend for Never {
    fn read_page(&self, _pgoff: u64, _page: &Arc<CachePage>) -> Result<(), i64> {
        Ok(())
    }
    fn read_pages(&self, _first: u64, _pages: &[Arc<CachePage>]) -> Result<(), i64> {
        Ok(())
    }
    fn write_run(&self, _first: u64, _pages: &[Arc<CachePage>], _size: u64) -> Result<(), i64> {
        Ok(())
    }
    fn read_window(&self) -> u64 {
        1
    }
}

#[test]
fn a_walk_over_live_files_defers_nothing() {
    let files: Vec<PageCache> = (0..16).map(|_| PageCache::with_backend(Arc::new(Never), 4 * 4096)).collect();
    let r = Reclaimer::of(&files.iter().collect::<Vec<_>>());
    let before = mm_core::grace::stats().waiting;
    let out = r.drop_clean();
    assert_eq!(out.dropped, 0, "no page was cached");
    assert_eq!(mm_core::grace::stats().waiting, before, "visiting 16 live files put references into the grace queue");
    drop(files);
}

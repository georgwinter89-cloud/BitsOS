//! The gate's descriptors. Each open of `/dev/bitsos/mcp` is one session (one command at a time), so the
//! service opens a pool of them as root at its start (the node is root-only; open files stay usable after the
//! drop) and every request leases one for its commands. A lease waits a bounded time for a free one.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

pub use gatelink::{DevLink, EIO, EPERM, Link};

/// errno values only this service names (Linux's numbers).
pub const EACCES: i32 = 13;

/// Free sessions.
pub struct Pool {
    free: Mutex<Vec<Box<dyn Link>>>,
    cv: Condvar,
    size: usize,
}

impl Pool {
    pub fn new(links: Vec<Box<dyn Link>>) -> Pool {
        let size = links.len();
        Pool { free: Mutex::new(links), cv: Condvar::new(), size }
    }
    pub fn size(&self) -> usize {
        self.size
    }
    /// A free session within `wait`, or None.
    pub fn take(&self, wait: Duration) -> Option<Lease<'_>> {
        let g = crate::lock(&self.free);
        let (mut g, _) = self.cv.wait_timeout_while(g, wait, |v| v.is_empty()).unwrap_or_else(PoisonError::into_inner);
        let link = g.pop()?;
        Some(Lease { pool: self, link: Some(link) })
    }
}

/// A session lent to one request; back into the pool when dropped.
pub struct Lease<'a> {
    pool: &'a Pool,
    link: Option<Box<dyn Link>>,
}

impl Lease<'_> {
    pub fn command(&mut self, line: &[u8]) -> Result<String, i32> {
        match self.link.as_mut() {
            Some(l) => l.command(line),
            None => Err(EIO),
        }
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(l) = self.link.take() {
            crate::lock(&self.pool.free).push(l);
            self.pool.cv.notify_one();
        }
    }
}

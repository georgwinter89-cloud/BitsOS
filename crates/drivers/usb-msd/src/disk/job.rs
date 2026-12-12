//! A request on its way through `MsdDisk::rw`'s runs.

/// One request: `done` blocks moved so far, `attempts` retries spent at the current position.
pub(super) struct Job<'a> {
    pub(super) write: bool,
    pub(super) lba: u64,
    pub(super) fua: bool,
    pub(super) data: Data<'a>,
    pub(super) done: u64,
    pub(super) attempts: u32,
}

/// The caller's side of a request.
pub(super) enum Data<'a> {
    In(&'a mut [u8]),
    Out(&'a [u8]),
}

impl<'a> Data<'a> {
    pub(super) fn len(&self) -> usize {
        match self {
            Data::In(b) => b.len(),
            Data::Out(b) => b.len(),
        }
    }
    pub(super) fn in_slice(&mut self, at: usize, len: usize) -> &mut [u8] {
        match self {
            Data::In(b) => &mut b[at..at + len],
            Data::Out(_) => &mut [],
        }
    }
    pub(super) fn out_slice(&self, at: usize, len: usize) -> &[u8] {
        match self {
            Data::Out(b) => &b[at..at + len],
            Data::In(_) => &[],
        }
    }
}

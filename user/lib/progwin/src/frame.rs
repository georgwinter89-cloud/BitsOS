//! The length frame every line between bitscomp and a process of its own uses: a little-endian u32 length, then
//! that many bytes of the message. One reader for all of them (the file view's `files_wire` and the program windows
//! read through this one): a partial frame waits for the rest, a frame longer than `MAX_FRAME` is refused before its
//! body is read.

use std::io::{self, Read, Write};

/// The largest frame either end accepts. A look carries only structure (a file view only the rows on screen, a
/// program window at most `look::MAX_ROWS` list rows), so a frame this big is a broken peer, not a big folder.
pub const MAX_FRAME: usize = 16 << 20;

/// The bytes a frame starts with before its body is written: room for the length, which `seal` fills in.
pub fn open() -> Vec<u8> {
    vec![0; 4]
}

/// A frame begun with `open` and its body written after the first four bytes, with its length filled in.
pub fn seal(mut v: Vec<u8>) -> Vec<u8> {
    let n = (v.len() - 4) as u32;
    v[..4].copy_from_slice(&n.to_le_bytes());
    v
}

/// Bytes read from a peer, cut into frames; a partial frame waits for the rest.
#[derive(Default)]
pub struct Frames {
    buf: Vec<u8>,
    /// Where the next frame starts in `buf` (taken frames are dropped in one go, not one drain per frame).
    at: usize,
}

impl Frames {
    /// Reads what `r` has now: a non-blocking reader stops at WouldBlock, a blocking one once a read came short or a
    /// whole frame is there (a read that filled the chunk exactly says nothing of more to come, and the next would
    /// wait with an event already here). Ok(false): the peer closed.
    pub fn fill(&mut self, r: &mut impl Read) -> io::Result<bool> {
        if self.at > 0 {
            self.buf.drain(..self.at);
            self.at = 0;
        }
        let mut chunk = [0u8; 64 * 1024];
        loop {
            match r.read(&mut chunk) {
                Ok(0) => return Ok(false),
                Ok(n) => {
                    self.buf.extend_from_slice(&chunk[..n]);
                    if n < chunk.len() || self.has_whole() {
                        return Ok(true);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(true),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// The next whole body, if one is there. A length over `MAX_FRAME` clears what was read and says so; the line
    /// is over then (nothing after it can be cut into frames).
    pub fn next_body(&mut self) -> Option<Result<Vec<u8>, String>> {
        let rest = &self.buf[self.at..];
        let len = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        if len > MAX_FRAME {
            self.buf.clear();
            self.at = 0;
            return Some(Err(format!("a frame of {len} bytes")));
        }
        let body = rest.get(4..4 + len)?.to_vec();
        self.at += 4 + len;
        Some(Ok(body))
    }

    /// Bytes read and not taken as a frame yet. After `next_body` took every whole frame, they are a frame begun
    /// and not ended: a peer that ends now ended in the middle of a message.
    pub fn unread(&self) -> usize {
        self.buf.len() - self.at
    }

    /// Whether a whole frame (or a refused length) waits, so `next_body` answers without a read.
    pub fn has_whole(&self) -> bool {
        let rest = &self.buf[self.at..];
        rest.get(..4).is_some_and(|l| {
            let len = u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize;
            len > MAX_FRAME || rest.len() >= 4 + len
        })
    }
}

/// Bytes waiting to go out to a peer that did not take them all yet (never dropped: the next write goes on).
#[derive(Default)]
pub struct Out {
    buf: Vec<u8>,
}

impl Out {
    pub fn push(&mut self, frame: Vec<u8>) {
        self.buf.extend(frame);
    }

    pub fn pending(&self) -> bool {
        !self.buf.is_empty()
    }

    /// How many bytes still wait.
    pub fn held(&self) -> usize {
        self.buf.len()
    }

    /// Writes what the peer takes now (non-blocking).
    pub fn flush(&mut self, w: &mut impl Write) -> io::Result<()> {
        while !self.buf.is_empty() {
            match w.write(&self.buf) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero)),
                Ok(n) => {
                    self.buf.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

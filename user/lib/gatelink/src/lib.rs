//! A session at the gate `/dev/bitsos/mcp` (root only; each open is one session, one command at a time), shared by
//! bitsmcp's pool and bitsinstall's single session: a command goes in as one write(2), its answer comes back as
//! text, a refusal as the write's errno.
#![forbid(unsafe_code)]

use std::io::{Read, Write};

/// errno values both services name (Linux's numbers).
pub const EPERM: i32 = 1;
pub const EIO: i32 = 5;

/// One gate session: a command in, its answer (text) or the write's errno out.
pub trait Link: Send {
    fn command(&mut self, line: &[u8]) -> Result<String, i32>;
}

/// A session on the node.
pub struct DevLink(std::fs::File);

impl DevLink {
    pub fn open(path: &str) -> std::io::Result<DevLink> {
        std::fs::OpenOptions::new().read(true).write(true).open(path).map(DevLink)
    }
}

impl Link for DevLink {
    fn command(&mut self, line: &[u8]) -> Result<String, i32> {
        // One write(2) is one command; the node takes it whole or answers an errno.
        match self.0.write(line) {
            Ok(n) if n == line.len() => {}
            Ok(_) => return Err(EIO),
            Err(e) => return Err(e.raw_os_error().unwrap_or(EIO)),
        }
        let mut out = Vec::new();
        self.0.read_to_end(&mut out).map_err(|e| e.raw_os_error().unwrap_or(EIO))?;
        String::from_utf8(out).map_err(|_| EIO)
    }
}

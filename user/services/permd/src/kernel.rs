//! The kernel's side (`/dev/bitsos/permd`, crates/policy-mcp node.rs): the rules handed over as text, the asks
//! read as lines, the answers written. `Kernel` is the seam the tests fake.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::sync::Mutex;

pub const NODE: &str = "/dev/bitsos/permd";

pub trait Kernel: Send + Sync {
    /// A program's whole rule set (`policy::text`); Err: the kernel's reason.
    fn set_rules(&self, id: u64, text: &str) -> Result<(), String>;
    /// Back to the default for foreign programs.
    fn forget(&self, id: u64) -> Result<(), String>;
    fn set_default(&self, text: &str) -> Result<(), String>;
    /// Georg's answer to ask `id` (Err: it ended meanwhile, or the node refused).
    fn answer(&self, id: u64, allow: bool) -> Result<(), String>;
    /// `show <id>`, `show default`, `pending`: the kernel's view as text.
    fn show(&self, what: &str) -> Result<String, String>;
    /// The programs with rules of their own in the kernel.
    fn ruled(&self) -> Result<Vec<u64>, String> {
        self.show("programs")?.split_whitespace().map(|w| w.parse().map_err(|_| format!("the kernel named {w:?} as a program"))).collect()
    }
}

/// One session of the node for commands (each write one command, its answer read back).
pub struct Node {
    f: Mutex<File>,
}

impl Node {
    /// Opens a session; only the boot's /bin/permd as root is let in (EACCES otherwise).
    pub fn open(path: &str) -> Result<File, String> {
        OpenOptions::new().read(true).write(true).open(path).map_err(|e| format!("{path}: {e}"))
    }

    pub fn new(f: File) -> Node {
        Node { f: Mutex::new(f) }
    }

    fn command(&self, text: &str) -> Result<String, String> {
        let mut f = self.f.lock().map_err(|_| String::from("the node's lock is poisoned"))?;
        let wrote = f.write(text.as_bytes());
        let mut buf = vec![0u8; 64 * 1024];
        let n = f.read(&mut buf).map_err(|e| format!("reading the node's answer: {e}"))?;
        let reply = String::from_utf8_lossy(&buf[..n]).into_owned();
        match (wrote, reply.strip_prefix("ok")) {
            (Ok(_), Some(rest)) => Ok(rest.trim_start_matches(' ').trim_start_matches('\n').trim_end().to_string()),
            (_, _) => Err(reply.strip_prefix("err ").map_or_else(|| format!("the node answered {reply:?}"), |r| r.trim_end().to_string())),
        }
    }
}

impl Kernel for Node {
    fn set_rules(&self, id: u64, text: &str) -> Result<(), String> {
        self.command(&format!("rules {id}\n{text}")).map(drop)
    }
    fn forget(&self, id: u64) -> Result<(), String> {
        self.command(&format!("forget {id}")).map(drop)
    }
    fn set_default(&self, text: &str) -> Result<(), String> {
        self.command(&format!("default\n{text}")).map(drop)
    }
    fn answer(&self, id: u64, allow: bool) -> Result<(), String> {
        self.command(&format!("answer {id} {}", if allow { "allow" } else { "deny" })).map(drop)
    }
    fn show(&self, what: &str) -> Result<String, String> {
        self.command(what)
    }
}

/// The listening session: `listen`, then one line per ask (blocking reads).
pub struct Listener {
    f: File,
    buf: Vec<u8>,
}

impl Listener {
    pub fn new(mut f: File) -> Result<Listener, String> {
        f.write_all(b"listen").map_err(|e| format!("listen: {e} (another permd listens?)"))?;
        Ok(Listener { f, buf: Vec::new() })
    }

    /// The next whole line (blocks until the kernel has one).
    pub fn next_line(&mut self) -> Result<String, String> {
        loop {
            if let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
                let l: Vec<u8> = self.buf.drain(..=i).collect();
                return Ok(String::from_utf8_lossy(&l[..l.len() - 1]).into_owned());
            }
            let mut chunk = vec![0u8; 64 * 1024];
            match self.f.read(&mut chunk) {
                Ok(0) => return Err(String::from("the node ended the stream")),
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("reading asks: {e}")),
            }
        }
    }
}

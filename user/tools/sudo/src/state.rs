//! sudo's and passwd's state files under /run (tmpfs, root's, gone at every boot as Linux's /run): the time stamps
//! (`ts`) and faillock's tally (`faillock`), one file per user. A file is held with flock(LOCK_EX) while it is read
//! and written back, as pam_faillock locks its tally: parallel runs count one after another and none is lost.

use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

pub struct Held {
    f: std::fs::File,
    path: String,
}

impl Held {
    /// `dir/user`, made root-only when missing, locked until dropped.
    pub fn open(dir: &str, user: &str) -> Result<Held, String> {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("{dir}: {e}"))?;
        let path = format!("{dir}/{user}");
        let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(&path).map_err(|e| format!("{path}: {e}"))?;
        f.lock().map_err(|e| format!("{path}: lock: {e}"))?;
        Ok(Held { f, path })
    }

    pub fn read(&mut self) -> Result<String, String> {
        let mut s = String::new();
        self.f.seek(SeekFrom::Start(0)).and_then(|_| self.f.read_to_string(&mut s)).map_err(|e| format!("{}: {e}", self.path))?;
        Ok(s)
    }

    /// `line` added at the end, nothing before it touched (a failed or cut write loses no earlier line).
    pub fn append(&mut self, line: &str) -> Result<(), String> {
        let w = |f: &mut std::fs::File| -> std::io::Result<()> {
            f.seek(SeekFrom::End(0))?;
            f.write_all(line.as_bytes())
        };
        w(&mut self.f).map_err(|e| format!("{}: {e}", self.path))
    }

    /// The whole file becomes `text`, in place.
    pub fn write(&mut self, text: &str) -> Result<(), String> {
        let w = |f: &mut std::fs::File| -> std::io::Result<()> {
            f.set_len(0)?;
            f.seek(SeekFrom::Start(0))?;
            f.write_all(text.as_bytes())
        };
        w(&mut self.f).map_err(|e| format!("{}: {e}", self.path))
    }
}

//! RV-12 and R8a at the volume: CONFIG.TXT's guarded lines checked against what the disk holds, under the volume
//! lock that the rename or removal itself takes. A check outside it (on the page cache, before the moved file's
//! write-back) let a write landing in between reach the disk unchecked (audit A4).

use crate::file::Buf;
use crate::protect::{self, Class};
use crate::vol::{State, Volume};
use uapi::errno::*;

impl Volume {
    /// The bytes of file `ino` on the disk (CONFIG.TXT's size limit: no copy of gigabytes for a check).
    fn text_on_disk(&self, st: &mut State, ino: u64) -> Result<Buf, i64> {
        let size = Self::node(st, ino)?.e.size as u64;
        if size > protect::CONFIG_MAX {
            return Err(self.refused("config.size", ino, EFBIG));
        }
        let bps = self.geo.bps;
        let mut b = Buf::zeroed((size as usize).div_ceil(bps) * bps, true)?;
        let plan = self.read_plan(st, ino, 0, b.bytes.len())?;
        self.read_extents(&plan, 0, &mut b.bytes)?;
        b.bytes.truncate(size as usize);
        Ok(b)
    }

    /// CONFIG.TXT's text on the disk now (the write-back's check against it, `Data::config_check`).
    pub(crate) fn config_on_disk(&self, ino: u64) -> Result<Buf, i64> {
        let mut st = self.lock()?;
        self.text_on_disk(&mut st, ino)
    }

    /// The node `ino` of class `class` stops being CONFIG.TXT (removed, renamed away or replaced): refused while
    /// it holds a line of a key whose value may not go (`mcp`, MC-10), for root too: there is no caller here.
    pub(crate) fn guard_config_gone(&self, st: &mut State, ino: u64, class: Class) -> Result<(), i64> {
        if class != Class::Config {
            return Ok(());
        }
        let text = self.text_on_disk(st, ino)?;
        self.config_check(&text.bytes, b"", ino, "CONFIG.TXT would go while it holds a line only Georg may drop (RV-12)")
    }

    /// File `ino` becomes CONFIG.TXT, in place of `target` (None: there was none): its text may add or change no
    /// guarded line of the one it replaces (R8a/R8d).
    pub(crate) fn guard_config_lands(&self, st: &mut State, ino: u64, target: Option<u64>) -> Result<(), i64> {
        let before = match target {
            Some(t) => Some(self.text_on_disk(st, t)?),
            None => None,
        };
        let after = self.text_on_disk(st, ino)?;
        let old: &[u8] = before.as_ref().map_or(&[], |b| &b.bytes);
        self.config_check(old, &after.bytes, ino, "rename onto CONFIG.TXT would add or change a guarded line (R8a/R8d)")
    }

    /// A rename of `ino` (class `from`, now `to`) in place of `target`: CONFIG.TXT renamed away (to any name or
    /// folder) goes; a file renamed onto it lands. Renamed onto itself (another case) it stays what it was.
    pub(crate) fn guard_config_move(&self, st: &mut State, ino: u64, from: Class, dir: bool, to: Class, target: Option<u64>) -> Result<(), i64> {
        match (from == Class::Config, to == Class::Config) {
            (true, false) => self.guard_config_gone(st, ino, from),
            (false, true) if !dir => self.guard_config_lands(st, ino, target),
            _ => Ok(()),
        }
    }

    /// R8a/R8d: CONFIG.TXT's text `new` (in place of `old`) may drop guarded lines, never add or change one; a
    /// refusal is logged with `why` and counted.
    pub(crate) fn config_check(&self, old: &[u8], new: &[u8], ino: u64, why: &'static str) -> Result<(), i64> {
        protect::config_guard(old, new).map_err(|key| {
            klog::event!(Warn, "fat", "config.refused", key = key; "{}", why);
            self.refused("config", ino, EPERM)
        })
    }
}

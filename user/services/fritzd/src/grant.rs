//! The TV's free time and what fritzd keeps across starts (plan/spec/tv-block.md 4.3): a grant like bitsinstall's
//! (`until` and `set_at`, at most `MAX_S` for a timed one) or "bis auf Weiteres", and the pinned certificate of the
//! box. It differs from bitsinstall's `grant.rs` in what a start does: there a grant holds until its time, here a
//! timed grant found at start is ended whatever the clock says (V2 may start without a trustworthy wall clock, and
//! a crash skips the SIGTERM), so it is no shared type. Kept in `fritz.state`, written whole.

use crate::error::{hex, unhex};
use std::path::{Path, PathBuf};

/// The longest timed grant: one day.
pub const MAX_S: i64 = 24 * 3600;
pub const FILE: &str = "fritz.state";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    /// "bis auf Weiteres": survives a restart.
    Forever { set_at: i64 },
    /// Free until `until` (Unix seconds); ended at that time, at SIGTERM and at the next start.
    Until { until: i64, set_at: i64 },
}

impl Grant {
    /// The grant for `until` (None: until further notice), set at `now`. Err in plain German for a time that has
    /// passed or lies more than a day ahead.
    pub fn new(until: Option<i64>, now: i64) -> Result<Grant, String> {
        match until {
            None => Ok(Grant::Forever { set_at: now }),
            Some(u) if u <= now => Err("Diese Zeit ist schon vorbei".into()),
            Some(u) if u - now > MAX_S => Err("Höchstens 24 Stunden".into()),
            Some(u) => Ok(Grant::Until { until: u, set_at: now }),
        }
    }

    pub fn until(&self) -> Option<i64> {
        match self {
            Grant::Forever { .. } => None,
            Grant::Until { until, .. } => Some(*until),
        }
    }

    /// Whether the time is over at `now`: past `until`, or the clock went back before it was set (a clock that
    /// jumps back ends it rather than stretching it, as bitsinstall's grants do).
    pub fn over(&self, now: i64) -> bool {
        matches!(*self, Grant::Until { until, set_at } if now >= until || now < set_at)
    }
}

/// What fritz.state holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    pub pin: Option<[u8; 32]>,
    pub grant: Option<Grant>,
}

impl Saved {
    pub fn to_text(&self) -> String {
        let mut t = String::new();
        if let Some(p) = &self.pin {
            t.push_str(&format!("pin {}\n", hex(p)));
        }
        match self.grant {
            Some(Grant::Forever { set_at }) => t.push_str(&format!("free forever {set_at}\n")),
            Some(Grant::Until { until, set_at }) => t.push_str(&format!("free {until} {set_at}\n")),
            None => {}
        }
        t
    }

    /// The file's text; a line that does not read is the error (the caller says so and blocks: a grant it cannot
    /// read might have been a timed one).
    pub fn from_text(text: &str) -> Result<Saved, String> {
        let mut s = Saved::default();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let w: Vec<&str> = line.split_whitespace().collect();
            match w[..] {
                ["pin", h] => s.pin = Some(unhex(h).ok_or_else(|| format!("bad pin line {line:?}"))?),
                ["free", "forever", at] => {
                    s.grant = Some(Grant::Forever { set_at: at.parse().map_err(|_| format!("bad line {line:?}"))? })
                }
                ["free", u, at] => {
                    let (until, set_at) = (
                        u.parse().map_err(|_| format!("bad line {line:?}"))?,
                        at.parse().map_err(|_| format!("bad line {line:?}"))?,
                    );
                    s.grant = Some(Grant::Until { until, set_at });
                }
                _ => return Err(format!("unknown line {line:?}")),
            }
        }
        Ok(s)
    }
}

/// fritz.state in fritzd's own folder.
pub struct Store {
    pub path: PathBuf,
}

impl Store {
    /// The store in `dir`, made (0700) when it is not there.
    pub fn open(dir: &Path) -> Result<Store, String> {
        if !dir.is_dir() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        Ok(Store { path: dir.join(FILE) })
    }

    /// What the file holds; no file is nothing saved.
    pub fn load(&self) -> Result<Saved, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(t) => Saved::from_text(&t).map_err(|e| format!("{}: {e}", self.path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Saved::default()),
            Err(e) => Err(format!("{}: {e}", self.path.display())),
        }
    }

    pub fn save(&self, s: &Saved) -> Result<(), String> {
        svcevents::wholefile::write(&self.path, s.to_text().as_bytes(), 0o600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_800_000_000;

    /// A timed grant needs a time ahead and at most a day; it is over at its time and when the clock goes back
    /// before it was set; "bis auf Weiteres" is never over by the clock.
    #[test]
    fn timed_grants_and_the_clock() {
        assert_eq!(Grant::new(Some(T), T).unwrap_err(), "Diese Zeit ist schon vorbei");
        assert_eq!(Grant::new(Some(T + MAX_S + 1), T).unwrap_err(), "Höchstens 24 Stunden");
        let g = Grant::new(Some(T + MAX_S), T).unwrap();
        assert!(!g.over(T) && !g.over(T + MAX_S - 1));
        assert!(g.over(T + MAX_S) && g.over(T - 1));
        let f = Grant::new(None, T).unwrap();
        assert!(!f.over(T + 10 * MAX_S) && !f.over(0));
        assert_eq!((f.until(), g.until()), (None, Some(T + MAX_S)));
    }

    /// The file's text reads back to the same state; a line it does not know is an error, never skipped.
    #[test]
    fn the_file_reads_back() {
        for s in [
            Saved::default(),
            Saved { pin: Some([0xab; 32]), grant: Some(Grant::Until { until: T + 60, set_at: T }) },
            Saved { pin: None, grant: Some(Grant::Forever { set_at: T }) },
        ] {
            assert_eq!(Saved::from_text(&s.to_text()), Ok(s.clone()));
        }
        assert!(Saved::from_text("free soon\n").is_err());
        assert!(Saved::from_text("pin zz\n").is_err());
        assert!(Saved::from_text("free 1 x\n").is_err());
    }
}

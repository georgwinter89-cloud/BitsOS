//! The data volume at the start: the full-access grants live on /data, and the kernel mounts it when it is ready
//! (crates/fs-ext4 data.rs, one line in `/run/bitsos/data-state`). A fixed budget lost every grant whenever /data
//! took longer than it (a full pool with many snapshots opened after 20 s on the Mini-PC), so the service waits
//! for the kernel's word instead: the kernel's own waits are bounded, so the word always comes.

use std::time::Duration;

/// Where the kernel says what became of /data (`fs_ext4::data::STATE_FILE`).
pub const DATA_STATE: &str = "/run/bitsos/data-state";
/// How often the file is read while the kernel is still at work.
const POLL: Duration = Duration::from_millis(100);
/// How often a line says the service is still waiting.
const SAY_EVERY: Duration = Duration::from_secs(30);

/// One reading of the file.
#[derive(Debug, PartialEq, Eq)]
pub enum Word {
    /// The kernel is still waiting for a disk, opening or making the volume (or has not said anything yet).
    Pending(String),
    /// /data is mounted (read-only too: the grants can still be read).
    Mounted,
    /// /data will not come at this boot: the kernel's line.
    Never(String),
}

/// `text`: the file's content, None while it does not exist yet.
pub fn word(text: Option<&str>) -> Word {
    let line = text.map_or("", |t| t.lines().next().unwrap_or("").trim());
    match line.split_whitespace().next() {
        None => Word::Pending(String::from("not announced yet")),
        Some("waiting" | "creating") => Word::Pending(String::from(line)),
        Some("mounted") => Word::Mounted,
        Some(_) => Word::Never(String::from(line)),
    }
}

/// Waits until the kernel decided /data. Ok: mounted; Err: why it will not be at this boot.
pub fn decided(mut read: impl FnMut() -> Option<String>, mut sleep: impl FnMut(Duration), mut say: impl FnMut(&str)) -> Result<(), String> {
    let (mut waited, mut said) = (Duration::ZERO, Duration::ZERO);
    loop {
        match word(read().as_deref()) {
            Word::Mounted => {
                if !said.is_zero() {
                    say(&format!("/data is mounted after {} s; reading the full-access grants", waited.as_secs()));
                }
                return Ok(());
            }
            Word::Never(why) => return Err(format!("/data is not mounted at this boot ({why})")),
            Word::Pending(what) => {
                if waited >= said + SAY_EVERY {
                    say(&format!("still waiting for /data after {} s ({what})", waited.as_secs()));
                    said = waited;
                }
            }
        }
        sleep(POLL);
        waited += POLL;
    }
}

/// `decided` on the real file and clock.
pub fn wait() -> Result<(), String> {
    decided(|| std::fs::read_to_string(DATA_STATE).ok(), std::thread::sleep, crate::log::info)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every line the kernel writes reads as waiting, mounted or never.
    #[test]
    fn words() {
        assert_eq!(word(None), Word::Pending(String::from("not announced yet")));
        assert_eq!(word(Some("waiting\n")), Word::Pending(String::from("waiting")));
        assert_eq!(word(Some("creating\n")), Word::Pending(String::from("creating")));
        assert_eq!(word(Some("mounted pool rw\n")), Word::Mounted);
        assert_eq!(word(Some("mounted pool ro\n")), Word::Mounted);
        assert_eq!(word(Some("skipped no boot stick\n")), Word::Never(String::from("skipped no boot stick")));
        assert_eq!(word(Some("failed no room\n")), Word::Never(String::from("failed no room")));
    }

    /// A volume that comes after 25 s is waited for (the old budget gave up at 20 s), and quietly.
    #[test]
    fn a_slow_volume_is_waited_for_past_the_old_twenty_seconds() {
        // 25 s of "waiting" (the Mini-PC's full pool), then mounted.
        let mut reads = 0u32;
        let mut lines = Vec::new();
        let r = decided(
            || {
                reads += 1;
                Some(String::from(if reads <= 250 { "waiting\n" } else { "mounted pool rw\n" }))
            },
            |_| {},
            |l| lines.push(String::from(l)),
        );
        assert_eq!(r, Ok(()));
        assert_eq!(reads, 251);
        // Under 30 s nothing is said: a normal start stays quiet.
        assert!(lines.is_empty(), "{lines:?}");
    }

    /// A long wait is said every 30 s, and its end too.
    #[test]
    fn a_long_wait_is_said_every_thirty_seconds() {
        let mut reads = 0u32;
        let mut lines = Vec::new();
        let r = decided(
            || {
                reads += 1;
                (reads > 700).then(|| String::from("mounted pool rw\n"))
            },
            |_| {},
            |l| lines.push(String::from(l)),
        );
        assert_eq!(r, Ok(()));
        assert_eq!(
            lines,
            [
                "still waiting for /data after 30 s (not announced yet)",
                "still waiting for /data after 60 s (not announced yet)",
                "/data is mounted after 70 s; reading the full-access grants",
            ]
        );
    }

    /// The kernel's refusal ends the wait at once, with its reason.
    #[test]
    fn a_volume_the_kernel_gave_up_on_ends_the_wait_at_once() {
        let mut reads = 0u32;
        let r = decided(
            || {
                reads += 1;
                Some(String::from(if reads < 3 { "waiting\n" } else { "skipped boot volume on the NVMe, no window\n" }))
            },
            |_| {},
            |_| {},
        );
        assert_eq!(r, Err(String::from("/data is not mounted at this boot (skipped boot volume on the NVMe, no window)")));
        assert_eq!(reads, 3);
    }
}

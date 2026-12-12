//! sudo's time stamps (sudoers `timestamp_timeout` 5 minutes, `timestamp_type` tty): after a right password the
//! same terminal session asks no more for 5 minutes. A record is kept per user in `DIR` (tmpfs, gone at every
//! boot as Linux's /run/sudo/ts), one line `<key> <seconds>` each. The key is the terminal and its session (the
//! session id and the leader's start time, so a new session on the same terminal asks again); without a terminal
//! it is the parent process (sudo's fallback, `ppid`). Seconds count CLOCK_BOOTTIME, which only moves forward;
//! a record from the future counts for nothing.

pub const DIR: &str = "/run/sudo/ts";
pub const TIMEOUT_S: i64 = 5 * 60;

fn records(text: &str) -> impl Iterator<Item = (&str, i64)> {
    text.lines().filter_map(|l| {
        let (k, t) = l.rsplit_once(' ')?;
        Some((k, t.parse().ok()?))
    })
}

/// Whether `key` has a record younger than the timeout at `now`.
pub fn valid(text: &str, key: &str, now: i64) -> bool {
    records(text).any(|(k, t)| k == key && t <= now && now - t < TIMEOUT_S)
}

/// The text with `key`'s record set to `now`; records that ran out go.
pub fn updated(text: &str, key: &str, now: i64) -> String {
    let mut out = removed(text, key, now);
    out.push_str(&format!("{key} {now}\n"));
    out
}

/// The text without `key`'s record (`sudo -k`) and without records that ran out.
pub fn removed(text: &str, key: &str, now: i64) -> String {
    records(text).filter(|(k, t)| *k != key && *t <= now && now - t < TIMEOUT_S).map(|(k, t)| format!("{k} {t}\n")).collect()
}

/// The record's key: `tty=<path> sid=<sid> start=<ticks>` or `ppid=<pid> start=<ticks>`. Spaces and newlines in a
/// path are replaced, so a key is always one word list of one line.
pub fn key(tty: Option<(&str, u32, u64)>, ppid: (u32, u64)) -> String {
    match tty {
        Some((path, sid, start)) => format!("tty={} sid={sid} start={start}", path.replace([' ', '\n'], "_")),
        None => format!("ppid={} start={}", ppid.0, ppid.1),
    }
}

/// Field 22 of /proc/<pid>/stat (starttime in clock ticks), read after the command name's closing bracket.
pub fn start_time(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

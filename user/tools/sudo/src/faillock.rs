//! Arch's pam_faillock defaults (faillock.conf: deny = 3, fail_interval = 900, unlock_time = 600): three wrong
//! passwords within 15 minutes lock sudo for that user for 10 minutes after the last one, and a right password
//! clears the count. Kept in `DIR` (tmpfs, as Arch's /run/faillock), one line per failure (CLOCK_BOOTTIME seconds),
//! read and written under the file's lock (`state::Held`). sudo and passwd both count here, so a program that is not
//! Georg cannot try more than three guesses every ten minutes, in parallel neither.

pub const DIR: &str = "/run/faillock";
pub const DENY: usize = 3;
pub const FAIL_INTERVAL_S: i64 = 900;
pub const UNLOCK_S: i64 = 600;

fn recent(text: &str, now: i64) -> Vec<i64> {
    text.lines().filter_map(|l| l.trim().parse::<i64>().ok()).filter(|t| *t <= now && now - t < FAIL_INTERVAL_S).collect()
}

/// Seconds until the lock ends, when it holds at `now`.
pub fn locked(text: &str, now: i64) -> Option<i64> {
    let r = recent(text, now);
    let last = *r.iter().max()?;
    (r.len() >= DENY && now - last < UNLOCK_S).then(|| UNLOCK_S - (now - last))
}

/// The answer to one password.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Right,
    Wrong,
    /// The tally holds (seconds left): the password was not even checked and is not counted, as pam_faillock's
    /// `authfail` writes nothing while the account is locked.
    Locked(i64),
}

/// Seconds the lock still holds for `user` now (pam_faillock `preauth`: its lines come before the prompt).
pub fn locked_now(user: &str) -> Result<Option<i64>, String> {
    let mut t = crate::state::Held::open(DIR, user)?;
    Ok(locked(&t.read()?, crate::sys::boottime()))
}

/// One password under the tally's lock: refused unseen while the lock holds, else counted as a failure first and
/// only then checked; a right one clears the count afterwards. pam_faillock writes its record before the answer too:
/// a store that cannot take the line (a full /run) refuses right and wrong passwords alike, before the hash is
/// asked, and a run killed at any point after the line leaves it counted. Every read or write that fails is an Err:
/// sudo and passwd then refuse, never guess on uncounted.
pub fn try_password(user: &str, hash: &str, secret: &bitsinstall::auth::Secret) -> Result<Verdict, String> {
    let mut t = crate::state::Held::open(DIR, user)?;
    let text = t.read()?;
    let now = crate::sys::boottime();
    if let Some(left) = locked(&text, now) {
        return Ok(Verdict::Locked(left));
    }
    t.append(&format!("{now}\n"))?;
    if bitsinstall::auth::check(hash, secret)? {
        t.write("")?;
        return Ok(Verdict::Right);
    }
    Ok(Verdict::Wrong)
}

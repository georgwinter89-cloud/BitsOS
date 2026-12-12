//! sudo's log lines (sudoers logging.c), written to the kernel log, which the journal keeps. They are in English
//! whatever the user's language (sudoers logs in its own locale). Facility authpriv: notice for a command that ran
//! (syslog_goodpri), alert for a refusal (syslog_badpri).

pub const NOTICE: u8 = 85;
pub const ALERT: u8 = 81;

/// One line: `<pri>sudo: <user> : [<why> ; ]TTY=<tty> ; PWD=<pwd> ; USER=<target> ; COMMAND=<cmd>`.
pub fn line(pri: u8, user: &str, why: Option<&str>, tty: &str, pwd: &str, target: &str, cmd: &str) -> String {
    let why = why.map_or_else(String::new, |w| format!("{w} ; "));
    format!("<{pri}>sudo: {user} : {why}TTY={tty} ; PWD={pwd} ; USER={target} ; COMMAND={cmd}\n")
}

/// logging.c `log_failure`: the wrong passwords of one run.
pub fn attempts(n: u32) -> String {
    if n == 1 { String::from("1 incorrect password attempt") } else { format!("{n} incorrect password attempts") }
}

/// logging.c `log_denial` for a user without a sudoers rule.
pub const NOT_IN_SUDOERS: &str = "user NOT in sudoers";
/// pam_faillock's line when the tally holds (pam_syslog, LOG_NOTICE; the same facility).
pub fn faillock_locked(user: &str) -> String {
    format!("<85>sudo: pam_faillock(sudo:auth): Consecutive login failures for user {user} account temporarily locked\n")
}
/// BitsOS's own refusal: the assistant's tree without Georg's time grant (not a line of sudo's).
pub const TREE_WITHOUT_GRANT: &str = "the assistant's tree has no sudo grant (BitsOS)";

//! STB: sudo and passwd as Arch's behave, built after sudo-rs's way (the Rust sudo Ubuntu ships) but without PAM:
//! the password is checked against the yescrypt hash in the root-only store (bitsinstall `auth`), the rules come
//! from /etc/sudoers (`sudoers`), a right password counts 5 minutes per terminal session (`ts`), three wrong ones
//! lock for 10 minutes as Arch's pam_faillock (`faillock`, counted under a lock: `state`), and the words are sudo's
//! own (`msg`, the log lines `log`); the command gets sudoers' default environment (`env`). The assistant's
//! tree never types a password: it gets sudo only while Georg's time grant `sudo` runs (Strg+Alt+G).
//! Both programs are set-uid root in the initramfs (/bin/sudo, /bin/passwd; xtask `image`); the kernel gives them
//! euid 0 as Linux does (crates/proc exec `fill_uid`). Unsafe code lives in `sys` alone.
#![deny(unsafe_code)]

pub mod env;
pub mod faillock;
pub mod log;
pub mod msg;
pub mod pass;
pub mod state;
pub mod sudoers;
pub mod sys;
pub mod ts;
pub mod users;

pub const PASSWD: &str = "/etc/passwd";
pub const GROUP: &str = "/etc/group";
pub const SUDOERS: &str = "/etc/sudoers";
/// sudoers `passwd_tries`.
pub const TRIES: u32 = 3;
/// sudoers `passwd_timeout` (minutes): a prompt left alone ends.
pub const PASSWD_TIMEOUT_MS: i32 = 5 * 60 * 1000;
/// The pause after a wrong password (sudo's PAM delay, pam_faildelay's default on Arch: 2 s).
pub const FAIL_DELAY_MS: u64 = 2000;

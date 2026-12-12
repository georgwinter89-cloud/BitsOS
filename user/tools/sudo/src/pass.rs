//! Reading a password as sudo's `tgetpass`: from the terminal (/dev/tty, which is the caller's controlling
//! terminal) with echo off, or with -S one line from standard input, byte by byte so the command gets the rest.
//! A prompt left alone ends after `passwd_timeout`. The bytes go straight into a `Secret` (wiped when dropped).

use crate::sys;
use bitsinstall::auth::Secret;
use std::io::Write;

pub enum Got {
    Password(Secret),
    /// End of input before a line (Ctrl+D, a closed pipe).
    Eof,
    TimedOut,
    /// No terminal to ask on (and no -S).
    NoTerminal,
}

/// One line from `r`, waiting at most `timeout_ms` for each byte (Some: the poll target). The newline is not kept.
fn line(r: &mut impl std::io::Read, poll: Option<&std::fs::File>, timeout_ms: i32) -> Result<Got, String> {
    let mut buf = zeroize::Zeroizing::new(Vec::new());
    let mut b = [0u8; 1];
    loop {
        if let Some(f) = poll
            && !sys::readable(f, timeout_ms)?
        {
            return Ok(Got::TimedOut);
        }
        match r.read(&mut b) {
            Ok(0) if buf.is_empty() => return Ok(Got::Eof),
            Ok(0) => break,
            Ok(_) if b[0] == b'\n' || b[0] == b'\r' => break,
            Ok(_) => buf.push(b[0]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("reading the password: {e}")),
        }
    }
    zeroize::Zeroize::zeroize(&mut b);
    Ok(Got::Password(Secret::new(std::mem::take(&mut *buf))))
}

/// From standard input when it is a terminal (passwd --first on the console): the prompt on stdout, echo off, and
/// every second `stop()` is asked whether to give up waiting (Ok(None)).
pub fn from_console(prompt: &str, stop: &dyn Fn() -> bool) -> Result<Option<Got>, String> {
    let mut fd0 = std::fs::File::from(std::io::stdin().as_fd().try_clone_to_owned().map_err(|e| format!("stdin: {e}"))?);
    if !sys::isatty(&fd0) {
        return Ok(Some(Got::NoTerminal));
    }
    let mut out = std::io::stdout();
    let got = {
        let _quiet = sys::echo_off(&fd0)?;
        out.write_all(prompt.as_bytes()).and_then(|_| out.flush()).map_err(|e| format!("stdout: {e}"))?;
        loop {
            if sys::readable(&fd0, 1000)? {
                let poll = fd0.try_clone().map_err(|e| format!("stdin: {e}"))?;
                break Some(line(&mut fd0, Some(&poll), crate::PASSWD_TIMEOUT_MS)?);
            }
            if stop() {
                break None;
            }
        }
    };
    out.write_all(b"\n").and_then(|_| out.flush()).map_err(|e| format!("stdout: {e}"))?;
    Ok(got)
}

/// From the terminal: the prompt on it, echo off while the line is typed.
pub fn from_tty(prompt: &str, timeout_ms: i32) -> Result<Got, String> {
    let Ok(mut tty) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty") else { return Ok(Got::NoTerminal) };
    if !sys::isatty(&tty) {
        return Ok(Got::NoTerminal);
    }
    // Echo off first, then the prompt (sudo's order): nothing typed after the prompt shows.
    let got = {
        let _quiet = sys::echo_off(&tty)?;
        tty.write_all(prompt.as_bytes()).map_err(|e| format!("/dev/tty: {e}"))?;
        let poll = tty.try_clone().map_err(|e| format!("/dev/tty: {e}"))?;
        line(&mut tty, Some(&poll), timeout_ms)
    };
    // The newline the user typed was not echoed.
    tty.write_all(b"\n").map_err(|e| format!("/dev/tty: {e}"))?;
    got
}

/// With -S: the prompt on stderr (unless empty), one line from stdin.
pub fn from_stdin(prompt: &str, timeout_ms: i32) -> Result<Got, String> {
    if !prompt.is_empty() {
        let mut e = std::io::stderr();
        e.write_all(prompt.as_bytes()).and_then(|_| e.flush()).map_err(|e| format!("stderr: {e}"))?;
    }
    // A descriptor of its own, read unbuffered: std's Stdin would buffer past the line the command must get.
    let mut fd0 = std::fs::File::from(std::io::stdin().as_fd().try_clone_to_owned().map_err(|e| format!("stdin: {e}"))?);
    let poll = fd0.try_clone().map_err(|e| format!("stdin: {e}"))?;
    line(&mut fd0, Some(&poll), timeout_ms)
}

use std::os::fd::AsFd;

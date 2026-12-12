//! Questions at the terminal. A passphrase is read without echo where the terminal allows it (`stty` on Unix, the console mode on Windows).

use std::fmt::Display;
use std::io::{self, BufRead, Write};
use std::path::Path;

/// An error the installer goes on after, the way it always did (build rule 6: reported): one line on stderr, so the
/// answers and notes on stdout stay what they were. Host tools have no klog and no counter; the line is the report.
pub fn note_err(what: &str, e: &dyn Display) {
    let line = format!("bitsos-install: note: {what}: {e}");
    #[cfg(test)]
    NOTED.with(|n| n.borrow_mut().push(line.clone()));
    eprintln!("{line}");
}

/// `Ok` passes through; an error is noted ([`note_err`]) and becomes `None`. `what` is only made for an error.
pub fn report<T, E: Display>(r: Result<T, E>, what: impl FnOnce() -> String) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            note_err(&what(), &e);
            None
        }
    }
}

/// Something that may really not be there: NotFound is `Ok(None)`, every other error stays one.
pub fn absent<T>(r: io::Result<T>) -> io::Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The words of a stop on something that cannot be read: `what` (a path) and the error.
pub fn unreadable(what: impl Display, e: &dyn Display) -> String {
    format!("{what} cannot be read ({e})")
}

/// Something that may really not be there: NotFound is a quiet `None`, any other error is noted and `None` too.
pub fn report_absent<T>(r: io::Result<T>, what: impl FnOnce() -> String) -> Option<T> {
    report(absent(r), what).flatten()
}

/// Takes away a file the installer no longer wants. Not there is fine; another error is noted and the file stays,
/// as it always did (what comes next checks or replaces it).
pub fn discard(p: &Path) {
    report(absent(std::fs::remove_file(p)), || format!("cannot remove {}", p.display()));
}

/// An environment variable that may not be set. A value that is not UTF-8 is noted and counts as not set, as
/// `std::env::var(..).ok()` always took it.
pub fn env_var(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(v) => Some(v),
        Err(std::env::VarError::NotPresent) => None,
        Err(e) => {
            note_err(&format!("environment variable {name}"), &e);
            None
        }
    }
}

#[cfg(test)]
thread_local! {
    static NOTED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The notes this test's thread wrote to stderr since the last call.
#[cfg(test)]
pub fn take_notes() -> Vec<String> {
    NOTED.with(|n| std::mem::take(&mut *n.borrow_mut()))
}

pub fn line(prompt: &str) -> Result<String, String> {
    print!("{prompt}");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut l = String::new();
    let n = io::stdin().lock().read_line(&mut l).map_err(|e| e.to_string())?;
    if n == 0 {
        return Err("the input ended; nothing was written".into());
    }
    Ok(l.trim_end_matches(['\n', '\r']).to_string())
}

/// y/n with a default for a bare Enter.
pub fn yes(prompt: &str, default: bool) -> Result<bool, String> {
    loop {
        let a = line(&format!("{prompt} [{}] ", if default { "Y/n" } else { "y/N" }))?;
        match a.trim().to_ascii_lowercase().as_str() {
            "" => return Ok(default),
            "y" | "yes" | "j" | "ja" => return Ok(true),
            "n" | "no" | "nein" => return Ok(false),
            _ => println!("Please answer y or n."),
        }
    }
}

#[cfg(unix)]
fn echo(on: bool) {
    // stty's exit status only says that stdin is no terminal (nothing echoes then); one that cannot start is noted.
    let st = std::process::Command::new("stty").arg(if on { "echo" } else { "-echo" }).stdin(std::process::Stdio::inherit()).status();
    report(st, || "cannot start stty, the passphrase may show while it is typed".into());
}
#[cfg(windows)]
fn echo(on: bool) {
    crate::devices::windows::user::echo(on);
}
#[cfg(not(any(unix, windows)))]
fn echo(_on: bool) {}

/// A secret: typed without echo; never printed back.
pub fn secret(prompt: &str) -> Result<String, String> {
    echo(false);
    let r = line(prompt);
    echo(true);
    println!();
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_noted_error_is_one_stderr_line_and_absence_is_none() {
        take_notes();
        assert_eq!(report(Ok::<u8, String>(1), || unreachable!("made only for an error")), Some(1));
        assert_eq!(report(Err::<u8, _>("gone"), || "reading x".into()), None);
        assert_eq!(take_notes(), ["bitsos-install: note: reading x: gone"]);
        let d = std::env::temp_dir().join(format!("bi-ui-{}", std::process::id()));
        assert!(absent(std::fs::read(d.join("none"))).unwrap().is_none());
        discard(&d.join("none"));
        assert!(take_notes().is_empty(), "a file that is not there is no error");
    }
}

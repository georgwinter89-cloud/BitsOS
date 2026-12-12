//! `bitsrun --windows FILE [ARGS]` (wave 53, plan/spec/windows-raeume.md): a Windows program or installer started
//! through BitsOS's `wine` launcher (user/ports/wine-launcher), which runs Wine as the person with the drive letters
//! written. Both are Wine's own start of one program (`wine X`), so the program stays in the start's process group
//! and the start lasts as long as the program: its window is known as this start's and opens in the room it was
//! started from. A program (`.exe`) is Wine's first argument, an installer (`.msi`) `msiexec /i`'s; Wine reads the
//! Linux path in both (msiexec as `\\?\unix\…`, Wine 11.22 on the Gaming-PC, 26.11.). Not `start /unix`: Wine's
//! `start` gives the program a session of its own (setsid), so its window could not be told from any other.

use std::ffi::OsString;

/// The launcher, found through PATH (\BITSOS2\bin\wine on the stick).
pub const WINE: &str = "wine";

/// The file's kind: the drive map's one check (laufwerke), shared with the file view.
pub use laufwerke::{WindowsKind as Kind, windows_kind as kind};

/// What runs: the launcher and its arguments.
pub fn command(file: &str, args: &[OsString]) -> Result<Vec<OsString>, String> {
    let head: Vec<&str> = match kind(file)? {
        Kind::Program => vec![WINE, file],
        Kind::Installer => vec![WINE, "msiexec", "/i", file],
    };
    Ok(head.into_iter().map(OsString::from).chain(args.iter().cloned()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(v: Vec<OsString>) -> Vec<String> {
        v.into_iter().map(|a| a.into_string().unwrap()).collect()
    }

    #[test]
    fn programs_and_installers_start_through_the_launcher() {
        assert_eq!(words(command("/data/Setup.EXE", &["/S".into()]).unwrap()), ["wine", "/data/Setup.EXE", "/S"]);
        assert_eq!(words(command("/data/office.Msi", &[]).unwrap()), ["wine", "msiexec", "/i", "/data/office.Msi"]);
        assert!(command("setup.exe", &[]).unwrap_err().contains("ganzen Pfad"));
        assert!(command("/data/readme.txt", &[]).unwrap_err().contains("kein Windows-Programm"));
        assert!(command("/data/exe", &[]).is_err(), "a name without a dot has no extension");
    }
}

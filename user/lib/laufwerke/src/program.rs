//! Which files a Windows room starts through Wine: a program (`.exe`) or an installer (`.msi`), told by the
//! extension in any case as Windows reads it. One check for bitsrun's Windows mode and the file view.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowsKind {
    Program,
    Installer,
}

/// The file's kind by its extension; it must be an absolute Linux path (Wine starts from the home folder, where a
/// relative name means something else).
pub fn windows_kind(file: &str) -> Result<WindowsKind, String> {
    if !file.starts_with('/') {
        return Err(format!("{file}: ein Windows-Programm braucht seinen ganzen Pfad (/data/…)"));
    }
    match file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
        Some("exe") => Ok(WindowsKind::Program),
        Some("msi") => Ok(WindowsKind::Installer),
        _ => Err(format!("{file}: kein Windows-Programm (.exe) und kein Windows-Installer (.msi)")),
    }
}

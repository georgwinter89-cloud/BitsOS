//! Wave 62: the last folder the person used in each program's file dialog, as Windows and KDE keep it, so the
//! next dialog of that program opens there when the program names no folder of its own. One line per program in
//! the person's XDG state (`~/.local/state/bitscomp/dateidialog.txt`, beside the session): its key (the app id or
//! executable the portal names), a tab, the folder as a `file://` URI (no tab or line break ever stands in one).
//! Written when the dialog answers with a choice.

use std::path::{Path, PathBuf};

pub fn file_of(home: &Path) -> PathBuf {
    home.join(".local/state/bitscomp/dateidialog.txt")
}

/// The folder `program` used last in `text` (a line that does not read is no folder).
pub fn find(text: &str, program: &str) -> Option<PathBuf> {
    text.lines().filter_map(|l| l.split_once('\t')).find(|(k, _)| *k == program).and_then(|(_, u)| crate::files_clip::path_of(u))
}

/// `text` with `program`'s line set to `folder` (the others kept as they were).
pub fn with(text: &str, program: &str, folder: &Path) -> String {
    let mut out: Vec<String> = text.lines().filter(|l| l.split_once('\t').is_none_or(|(k, _)| k != program)).map(str::to_string).collect();
    out.push(format!("{program}\t{}", crate::files_clip::uri(folder)));
    out.join("\n") + "\n"
}

/// The last folder of `program` (none when nothing was kept: a first dialog, a program without a name).
pub fn read(home: &Path, program: &str) -> Result<Option<PathBuf>, String> {
    if program.is_empty() {
        return Ok(None);
    }
    Ok(find(&load(&file_of(home))?, program))
}

/// Keeps `folder` as `program`'s (a program without a name keeps none; a name with a tab or line break is no key).
/// Two dialogs answering at once may lose one's line, never the file.
pub fn write(home: &Path, program: &str, folder: &Path) -> Result<(), String> {
    if program.is_empty() || program.contains(['\t', '\n']) {
        return Ok(());
    }
    let p = file_of(home);
    let old = load(&p)?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    crate::swap_file::write(&p, &with(&old, program, folder)).map_err(|e| format!("{}: {e}", p.display()))
}

fn load(p: &Path) -> Result<String, String> {
    crate::swap_file::read(p).map_err(|e| format!("{}: {e}", p.display()))
}

//! Wave 61 (Georg 27.11.): the program library's programs in the file view. bitscomp sends them (its one index,
//! files_page `programs_of`; the view never scans for programs of its own), and the view offers them:
//! "Anderes Programm wählen …" lists them all in its dialog (files_pick, wave 63), and the one chosen gets the
//! file as its last argument (a Windows program its Windows path); "Öffnen mit" weighs them by type (files_engine). Pictures open with Brave, the stick's or
//! the installed one (both are the library's `brave`), until BitsOS has a picture viewer of its own: it is their
//! default ("Standard") before what the file's type names.

use std::ffi::OsString;
use std::path::Path;

use bitsfiles::Program;

use crate::files_model::{Cmd, View};

/// The library's id of Brave (library_twin: the package and the stick launcher are one program).
const PICTURES_WITH: &str = "brave";

impl View {
    /// What the file is handed to `p` as: its Windows path for a Windows program, else its Linux path.
    fn file_arg(&self, p: &crate::files_wire::LibProgram, file: &Path) -> Result<String, String> {
        let shown = || bitsfiles::shown_file(file);
        if p.windows {
            return match self.room.location(file).windows {
                Some(Ok(w)) => Ok(w),
                _ => Err(format!("{} bekommt eine Datei nur mit einem Windows-Pfad; „{}“ hat keinen.", p.name, shown())),
            };
        }
        file.to_str().map(str::to_string).ok_or_else(|| format!("„{}“: der Name ist kein gültiger Text, kein Programm kann ihn übergeben bekommen.", shown()))
    }

    /// The library's program `i` opens `file`.
    pub fn open_other(&mut self, i: usize, file: &Path) -> Vec<Cmd> {
        let Some(p) = self.programs.get(i).cloned() else { return Vec::new() };
        match self.file_arg(&p, file) {
            Ok(arg) => vec![Cmd::Open(p.argv.iter().map(OsString::from).chain([OsString::from(arg)]).collect())],
            Err(e) => {
                self.note = Some(e);
                Vec::new()
            }
        }
    }

    /// PK-F (Georg 08.12.: "Datei öffnen, BitsOS installiert"): a package file's first choice is "Installieren",
    /// the Programme page with the file's plan; what installs is Georg's click on that page.
    pub fn with_package_install(&self, file: &Path, found: Vec<Program>) -> Vec<Program> {
        let Some(p) = file.to_str().filter(|p| p.starts_with('/') && p.ends_with(crate::programme::PACKAGE_SUFFIX)) else { return found };
        let address = format!("programme/{}{p}", crate::programme_view::FILE_WORD);
        let install = Program { id: "programme".into(), name: "Installieren".into(), argv: crate::page_app::argv(&address).into_iter().map(OsString::from).collect(), default: true };
        std::iter::once(install).chain(found.into_iter().map(|p| Program { default: false, ..p })).collect()
    }

    /// The programs for `file` as the engine found them, with Brave first as the default for a picture while
    /// the library has it (a program of the same name the engine found is the same one and goes).
    pub fn with_picture_default(&self, file: &Path, found: Vec<Program>) -> Vec<Program> {
        let Some(b) = self.programs.iter().find(|p| p.id == PICTURES_WITH).filter(|_| file.file_name().is_some_and(bitsfiles::is_picture)) else { return found };
        // A name that is no text no program gets: the engine found none for it and says so.
        let Ok(arg) = self.file_arg(b, file) else { return found };
        let argv = b.argv.iter().map(OsString::from).chain([OsString::from(arg)]).collect();
        let brave = Program { id: b.id.clone(), name: b.name.clone(), argv, default: true };
        std::iter::once(brave).chain(found.into_iter().filter(|p| p.name != b.name).map(|p| Program { default: false, ..p })).collect()
    }
}

#[cfg(test)]
#[path = "files_programs_tests.rs"]
mod tests;

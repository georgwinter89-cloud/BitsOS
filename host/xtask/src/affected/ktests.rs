//! The ktests a source file registers, as the register reads them (`testreg::scan_ktest::scan_file`), with the run a
//! `Run`/`RunHw` class names, and the programs the file starts (`"/bin/<name>"`), which only `affected` needs.
use crate::affected::literals::names_after;
use crate::testreg::runs::class_runs;
use crate::testreg::scan_ktest::scan_file;
use std::path::Path;

/// One registered test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reg {
    pub name: String,
    /// `Run("f/s")` / `RunHw("f/s")`: the scenario whose boot runs it.
    pub run: Option<String>,
}

/// What one file registers.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FileRegs {
    pub regs: Vec<Reg>,
    /// The file registers in a shape the register's reader does not follow, or a test of it has a class that is none
    /// of crates/ktest's: printed as unknown whenever the file's tests are affected, never left out.
    pub unread: bool,
    /// The programs the file names as `/bin/<name>`.
    pub bins: Vec<String>,
}

/// The registrations of the source `file` (repo-relative) with text `text`.
pub fn scan(file: &str, text: &str) -> FileRegs {
    let scanned = scan_file(Path::new(file), text);
    let mut out = FileRegs { unread: scanned.unread, ..FileRegs::default() };
    for f in scanned.found {
        match class_runs(&f.class) {
            Ok(c) => out.regs.push(Reg { name: f.name, run: c.named }),
            Err(_) => {
                // The register's lint names the class; here the test still counts, its run unknown.
                out.unread = true;
                out.regs.push(Reg { name: f.name, run: None });
            }
        }
    }
    if out.regs.is_empty() && !out.unread {
        return out;
    }
    let mut bins: Vec<String> = text.lines().filter(|l| !l.trim_start().starts_with("//")).flat_map(|l| names_after(l, "\"/bin/")).map(String::from).collect();
    bins.sort();
    bins.dedup();
    out.bins = bins;
    out
}

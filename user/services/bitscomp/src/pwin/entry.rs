//! What the library knows of a program with a window: a `.desktop` file's `X-BitsOS-Window` (and `X-BitsOS-Serve`),
//! tied to the program file its `TryExec` names, as the kernel's record of a connecting program will name it
//! (usys::label). Two sources may have them, each with the record it gets:
//! - the stick: root writes its files on the boot volume; the program lies in the stick's bin folder (its `Exec` is
//!   a launcher started through sh, so the program the kernel records is the one the launcher runs, `TryExec`), and
//!   the kernel names it by its path in the system's view;
//! - an installed package (bitsrun starts its programs in a view of their own, where the system's view has no name
//!   for the file): `TryExec` is the program's path in that view, and the kernel names the file (device, inode) and
//!   the package's program id, which it gives a process that executes a file of that package (crates/proc
//!   program_id.rs). The window's id is the package's name: its data folder /data/appdata/<name> is the window's.
//!
//! A script never owns a window: the kernel records its interpreter, which other programs run too. Wine's menu
//! entries are written by Windows programs: their keys are noted and not honoured.

use std::io::Read;
use std::path::Path;

use crate::library::{Entry, Index, Source};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowOf {
    /// The window's id (`X-BitsOS-Window`), also its data folder's name under /data/appdata.
    pub id: String,
    pub program: Program,
    /// What starts the service (`X-BitsOS-Serve`'s arguments after the program, through bitsrun for a package);
    /// empty: none.
    pub serve: Vec<String>,
}

/// The program file the kernel's record of a connecting program must name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Program {
    /// A stick program: its path in the system's view.
    Stick(String),
    /// A package's program: its file (st_dev, st_ino) in the package's tree, the package's program id, and its
    /// path in the package's view (`TryExec`, for the log).
    Package { file: (u64, u64), id: u32, path: String },
}

impl Program {
    /// Whether the record `f` names this program; `told` is the record's path when it is, here, the very file the
    /// process runs (`usys::label::Runs::told`).
    pub fn is(&self, told: Option<&str>, f: &usys::label::Fields) -> bool {
        match self {
            Program::Stick(p) => told == Some(p.as_str()),
            Program::Package { file, id, .. } => (f.dev, f.ino) == *file && f.program == *id,
        }
    }

    /// The program in the log's words.
    pub fn shown(&self) -> &str {
        match self {
            Program::Stick(p) | Program::Package { path: p, .. } => p,
        }
    }
}

/// An app id bitscomp's own windows use: a program window may not take it.
fn own_app_id(id: &str) -> bool {
    id == "bitscomp" || id.starts_with("bitscomp.")
}

/// Whether the file at `p` is a script (`#!`): the kernel records its interpreter, not the file.
fn script(p: &Path) -> Result<bool, String> {
    let mut head = [0u8; 2];
    let f = std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let n = f.take(2).read(&mut head).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(head[..n] == *b"#!")
}

const SCRIPT: &str = "is a script: the kernel names its interpreter, which other programs run too";

/// The window of entry `id` (file `p`) when `d` has the window key and its keys hold (a note says why not);
/// `program` checks the program file and names it as the kernel's record will, with the service's command.
fn keys(id: &str, d: &desktopentry::DesktopEntry, p: &Path, notes: &mut Vec<String>, program: impl FnOnce() -> Result<(Program, Vec<String>), String>) -> Option<WindowOf> {
    if d.window.is_empty() {
        if !d.serve.is_empty() {
            notes.push(format!("{}: {} without {}: no service", p.display(), desktopentry::SERVE_KEY, desktopentry::WINDOW_KEY));
        }
        return None;
    }
    let made = if !d.try_exec.starts_with('/') {
        Err(format!("needs TryExec with the program's absolute path (has {:?})", d.try_exec))
    } else if own_app_id(id) {
        Err(format!("the file's id {id} is bitscomp's own"))
    } else {
        program()
    };
    match made {
        Ok((program, serve)) => Some(WindowOf { id: d.window.clone(), program, serve }),
        Err(why) => {
            notes.push(format!("{}: {}={}: no program window: {why}", p.display(), desktopentry::WINDOW_KEY, d.window));
            None
        }
    }
}

/// The program and its service's arguments as one command (empty without `X-BitsOS-Serve`).
fn serve_exec(d: &desktopentry::DesktopEntry) -> Vec<String> {
    if d.serve.is_empty() { Vec::new() } else { std::iter::once(d.try_exec.clone()).chain(d.serve.iter().cloned()).collect() }
}

/// The window of stick entry `id` read from `d` (file `p`, the stick's bin folder `bin`), when its keys hold.
pub fn window_of(id: &str, d: &desktopentry::DesktopEntry, p: &Path, bin: &Path, notes: &mut Vec<String>) -> Option<WindowOf> {
    keys(id, d, p, notes, || {
        let exe = Path::new(&d.try_exec);
        if exe.parent() != Some(bin) {
            return Err(format!("its program {} is not in the stick's folder {}", d.try_exec, bin.display()));
        }
        if script(exe)? {
            return Err(format!("{} {SCRIPT}", d.try_exec));
        }
        Ok((Program::Stick(d.try_exec.clone()), serve_exec(d)))
    })
}

/// Where a package's files are: its tree (`current/root`) and its folder in /apps.
pub struct PackageAt<'a> {
    pub name: &'a str,
    pub root: &'a Path,
    pub dir: &'a Path,
}

/// The window of package entry `id` (file `p`), when its keys hold: the window is the package's name, `TryExec` a
/// program file of its tree, and the package has its program id.
pub fn package_window(at: &PackageAt, id: &str, d: &desktopentry::DesktopEntry, p: &Path, exe: &dyn Fn(&Path) -> bool, notes: &mut Vec<String>) -> Option<WindowOf> {
    keys(id, d, p, notes, || {
        let pkg = at.name;
        if d.window != pkg {
            return Err(format!("a package's window is its name {pkg} (its data folder /data/appdata/{pkg})"));
        }
        // Named as the view names it (its `/bin` is usr/bin), then followed to the file itself.
        let named = desktopentry::in_root(at.root, &d.try_exec, exe)?;
        let rel = named.strip_prefix(at.root).map_err(|_| format!("{} lies outside the package", named.display()))?;
        let real = desktopentry::resolve(at.root, &rel.to_string_lossy()).map_err(|e| e.why(&d.try_exec))?;
        if script(&real)? {
            return Err(format!("{} {SCRIPT}", d.try_exec));
        }
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(&real).map_err(|e| format!("{}: {e}", real.display()))?;
        let id = package_id(&at.dir.join("id"))?;
        let serve = serve_exec(d);
        let serve = if serve.is_empty() { serve } else { desktopentry::package_argv(at.root, pkg, &serve, exe)? };
        Ok((Program::Package { file: (m.dev(), m.ino()), id, path: d.try_exec.clone() }, serve))
    })
}

/// The package's program id (`/apps/<name>/id`, which bitspkg writes once at the first install and the kernel reads
/// at execve). bitspkg's own reader is not linked here: it would bring the package manager's crates (OpenPGP, zstd)
/// into the desktop for one number.
fn package_id(p: &Path) -> Result<u32, String> {
    let b = crate::library::read_bounded(p, 32).map_err(|e| format!("its program id {}: {e}", p.display()))?;
    let t = String::from_utf8_lossy(&b);
    t.trim().parse().map_err(|_| format!("its program id {} is no number ({:?})", p.display(), t.trim()))
}

/// A Wine menu entry that has the keys: they are not honoured there, and a note says so.
pub fn not_here(d: &desktopentry::DesktopEntry, p: &Path, source: &Source, notes: &mut Vec<String>) {
    if !d.window.is_empty() || !d.serve.is_empty() {
        notes.push(format!("{}: {} and {} count for the stick and packages only, not for {}", p.display(), desktopentry::WINDOW_KEY, desktopentry::SERVE_KEY, source.word()));
    }
}

/// The entries with a window whose program the record `f` names (`told`: as [`Program::is`]).
pub fn of_program<'a>(ix: &'a Index, told: Option<&str>, f: &usys::label::Fields) -> Vec<(&'a Entry, &'a WindowOf)> {
    ix.entries.iter().filter_map(|e| e.window.as_ref().filter(|w| w.program.is(told, f)).map(|w| (e, w))).collect()
}

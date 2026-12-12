//! "Öffnen" and "Öffnen mit": the programs that can open a file, the default first. The engine returns each
//! program's command; the view starts it. Windows programs and installers (`.exe`, `.msi`) start through Wine as
//! the Windows room starts them (`bitsrun --windows`); every other file by its MIME type (mime.rs) from the
//! program library's programs only (Georg 28.11.: bitscomp's one index, which reads each `.desktop` file's
//! MimeType; the engine scans no folder for programs of its own). Each `Candidate` brings how it opens a file: its
//! Exec line with the file codes (desktopentry fills them in) behind what starts the program itself, or a Windows
//! program's command that takes the file's Windows path.
//! Which programs, in which order, and the default follow freedesktop's mime-apps-spec as gio runs it (assoc.rs
//! reads the `mimeapps.list` files, which name desktop file ids; a candidate answers to the ids of the files it
//! was read from): for the file's type, then each of its parents (mime.rs `Kin`), every file's
//! [Added Associations] not removed by a stronger file, then the programs whose MimeType names the type, by name;
//! a [Removed Associations] line takes a program away for the weaker files and the parent types. The default is
//! the first usable one of the type's [Default Applications] (the files in order), else of its associations, then
//! the same for each parent.

use crate::assoc::{Group, Lists, paths};
use crate::error::{Error, Result};
use crate::mime::{Globs, Kin};
use desktopentry::{BITSRUN, DesktopEntry};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// The library's id of the program (`brave`), or `wine` for a Windows file.
    pub id: String,
    pub name: String,
    pub argv: Vec<OsString>,
    pub default: bool,
}

/// A program of the library as the engine weighs it for a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// The library's id.
    pub id: String,
    pub name: String,
    /// The desktop file ids mimeapps.list may name it by (`brave-browser.desktop`, and the stick's `brave.desktop`
    /// whose program it is).
    pub desktop_ids: Vec<String>,
    /// The `.desktop` file's MimeType.
    pub mime_types: Vec<String>,
    pub opens: Opens,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opens {
    /// A `.desktop` file's Exec `line` (with what `%i %c %k` stand for): `head` starts the program itself (bitsrun's
    /// view for a package, sh for a stick launcher, the terminal around it), the line's arguments after its program
    /// follow with the file codes filled in.
    Exec { head: Vec<String>, line: String, icon: String, location: String },
    /// A Windows program's command (through Wine): the file's Windows path goes last.
    Windows(Vec<String>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choices {
    pub mime: Option<String>,
    pub programs: Vec<Program>,
    /// What could not be used on the way (a program whose Exec is broken, a file without a Windows path), one
    /// line each.
    pub notes: Vec<String>,
}

/// Where the settings and the MIME database are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sources {
    pub data_dirs: Vec<PathBuf>,
    pub config_home: PathBuf,
    pub config_dirs: Vec<PathBuf>,
    /// XDG_CURRENT_DESKTOP's names, for the desktop's own `<name>-mimeapps.list`.
    pub desktops: Vec<String>,
}

impl Sources {
    /// The person's environment (HOME, XDG_CONFIG_HOME, XDG_CONFIG_DIRS, XDG_DATA_HOME, XDG_DATA_DIRS,
    /// XDG_CURRENT_DESKTOP).
    pub fn of_env() -> Result<Sources> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let Some(home) = var("HOME").map(PathBuf::from) else {
            return Err(Error { kind: crate::Kind::Unreadable("HOME ist nicht gesetzt: die Einstellungen der Programme sind nicht zu finden.".into()), path: None });
        };
        Ok(Sources {
            data_dirs: crate::mime::data_dirs_of_env(&home),
            config_home: var("XDG_CONFIG_HOME").filter(|d| d.starts_with('/')).map_or_else(|| home.join(".config"), PathBuf::from),
            config_dirs: var("XDG_CONFIG_DIRS").unwrap_or_else(|| "/etc/xdg".into()).split(':').filter(|d| d.starts_with('/')).map(PathBuf::from).collect(),
            desktops: var("XDG_CURRENT_DESKTOP").map(|d| d.split(':').filter(|n| !n.is_empty()).map(str::to_string).collect()).unwrap_or_default(),
        })
    }
}

/// The programs of `all` that open `file`; `windows` is the file's Windows path in a Windows room, or why it has
/// none (`Location::windows`).
pub fn choices(file: &Path, windows: Option<std::result::Result<&str, &laufwerke::PathError>>, all: &[Candidate], src: &Sources) -> Result<Choices> {
    let mut c = Choices::default();
    let Some(text) = file.to_str() else {
        c.notes.push("Der Name ist kein gültiger Text: kein Programm kann ihn übergeben bekommen.".into());
        return Ok(c);
    };
    if laufwerke::windows_kind(text).is_ok() {
        let argv = [BITSRUN, "--windows", text].map(OsString::from).to_vec();
        c.programs.push(Program { id: "wine".into(), name: "Wine".into(), argv, default: true });
        return Ok(c);
    }
    let Some(name) = file.file_name().and_then(|n| n.to_str()) else { return Ok(c) };
    let globs = Globs::read(&src.data_dirs)?;
    let Some(mime) = globs.type_of(name) else { return Ok(c) };
    c.mime = Some(mime.to_string());
    let kin = Kin::read(&src.data_dirs)?;
    let lists = Lists::read(&paths(&src.config_home, &src.config_dirs, &src.data_dirs, &src.desktops), &kin)?;
    // The lists name desktop file ids; each stands for the library program read from that file.
    let by_desktop: HashMap<&str, &str> = all.iter().flat_map(|p| p.desktop_ids.iter().map(|d| (d.as_str(), p.id.as_str()))).collect();
    let ours = |ids: Vec<String>| -> Vec<String> { ids.iter().filter_map(|d| by_desktop.get(d.as_str()).map(|id| id.to_string())).collect() };
    let mut usable = Usable { all, file: [text.to_string()], windows, made: HashMap::new() };
    let mut order: Vec<String> = Vec::new();
    let mut blocked: Vec<String> = Vec::new();
    let mut default = None;
    for t in kin.lineage(mime) {
        let from = order.len();
        for (added, removed) in lists.ids(Group::Added, &t).into_iter().zip(lists.ids(Group::Removed, &t)) {
            order.extend(ours(added).into_iter().filter(|id| !blocked.contains(id)).collect::<Vec<_>>());
            blocked.extend(ours(removed));
        }
        let mut own: Vec<(&str, &str)> = all.iter().filter(|p| p.mime_types.iter().any(|m| kin.unalias(m) == t) && !blocked.contains(&p.id)).map(|p| (p.id.as_str(), p.name.as_str())).collect();
        own.sort_by(|a, b| crate::sort::natural(a.1, b.1));
        order.extend(own.into_iter().map(|(id, _)| id.to_string()).collect::<Vec<_>>());
        dedup(&mut order);
        if default.is_none() {
            let candidates: Vec<String> = lists.ids(Group::Default, &t).into_iter().flat_map(ours).chain(order[from..].iter().cloned()).collect();
            default = candidates.into_iter().find(|id| usable.get(id, &mut c.notes).is_some());
        }
    }
    if let Some(d) = &default {
        order.retain(|id| id != d);
        order.insert(0, d.clone());
    }
    for id in order {
        if let Some(p) = usable.get(&id, &mut c.notes) {
            c.programs.push(Program { default: default.as_ref() == Some(&id), ..p });
        }
    }
    Ok(c)
}

/// Keeps the first of each id.
fn dedup(v: &mut Vec<String>) {
    let mut seen: Vec<String> = Vec::new();
    v.retain(|id| {
        let new = !seen.contains(id);
        if new {
            seen.push(id.clone());
        }
        new
    });
}

/// The programs by id, and each one's command for the file once it was asked for (None: it takes no file or
/// cannot be given this one; the reason a note once).
struct Usable<'a> {
    all: &'a [Candidate],
    file: [String; 1],
    windows: Option<std::result::Result<&'a str, &'a laufwerke::PathError>>,
    made: HashMap<String, Option<Program>>,
}

impl Usable<'_> {
    fn get(&mut self, id: &str, notes: &mut Vec<String>) -> Option<Program> {
        if let Some(p) = self.made.get(id) {
            return p.clone();
        }
        let p = self.all.iter().find(|p| p.id == id).and_then(|p| match self.argv(p) {
            Ok(Some(argv)) => Some(Program { id: id.to_string(), name: p.name.clone(), argv: argv.into_iter().map(OsString::from).collect(), default: false }),
            Ok(None) => None,
            Err(why) => {
                notes.push(format!("{id}: {why}"));
                None
            }
        });
        self.made.insert(id.to_string(), p.clone());
        p
    }

    /// What starts `p` with the file; None: its Exec takes no file.
    fn argv(&self, p: &Candidate) -> std::result::Result<Option<Vec<String>>, String> {
        match &p.opens {
            Opens::Exec { head, line, icon, location } => {
                let entry = DesktopEntry { exec_line: line.clone(), icon: icon.clone(), name: p.name.clone(), location: location.clone(), ..Default::default() };
                Ok(match entry.exec_with(&self.file)? {
                    Some(args) if args.is_empty() => return Err("Exec names no program".into()),
                    Some(args) => Some(head.iter().cloned().chain(args.into_iter().skip(1)).collect()),
                    None => None,
                })
            }
            Opens::Windows(argv) => match self.windows {
                Some(Ok(w)) => Ok(Some(argv.iter().cloned().chain([w.to_string()]).collect())),
                Some(Err(why)) => Err(format!("„{}“ hat keinen Windows-Pfad, den ein Windows-Programm bekommen könnte: {why}", self.file[0])),
                None => Err(format!("„{}“ hat keinen Windows-Pfad, den ein Windows-Programm bekommen könnte (kein Windows-Raum)", self.file[0])),
            },
        }
    }
}

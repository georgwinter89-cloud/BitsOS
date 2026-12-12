//! Wave 53: the library's fifth source, the Windows programs Wine knows (plan/spec/windows-raeume.md: a Windows
//! installer's programs in the library and the start search, with their icons, started through Wine). Two real
//! places hold the same list, so both are read (neither stands in for the other): the menu entries Wine's
//! winemenubuilder writes for every shortcut in the Start menu (`.local/share/applications/wine/Programs/**.desktop`
//! in the home Wine runs with, icons under `.local/share/icons/hicolor`), and the Start menu's `.lnk` shortcuts
//! themselves (`ProgramData` and each user's `AppData`), for a shortcut whose menu entry is not there; one name is
//! one entry, the menu entry's first. Every entry starts through BitsOS's `wine` launcher (never Wine's own loader:
//! the launcher writes the drive letters and runs as the person, wine-launcher/bitsos/wine).

use std::path::{Path, PathBuf};

use crate::library::{Entry, Icon, Scan, Source, desktop_id, entry_of, find_icon, fold, letter, read_as};

/// The launcher's places (wine-launcher/bitsos/wine: `HOME_DATA`, `PFX`).
pub const HOME: &str = "/data/home/1000";
pub const PREFIX: &str = "/data/windows";
/// BitsOS's Wine launcher, found through PATH.
pub const LAUNCHER: &str = "wine";
const START_MENU: &str = "Microsoft/Windows/Start Menu/Programs";
/// How deep the Start menu's folders are read (a link loop or a deep tree ends here).
const DEPTH: usize = 8;
pub const GENERIC: &str = "Windows-Programm";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folders {
    /// The home Wine runs with (its menu entries and icons).
    pub home: PathBuf,
    /// Wine's prefix, the Windows folder (C: is its drive_c).
    pub prefix: PathBuf,
}

impl Folders {
    pub fn system() -> Folders {
        Folders { home: PathBuf::from(HOME), prefix: PathBuf::from(PREFIX) }
    }

    /// The `applications` folder of Wine's home (its menu entries' desktop file ids start below it).
    fn applications(&self) -> PathBuf {
        self.home.join(".local/share/applications")
    }

    fn menu(&self) -> PathBuf {
        self.applications().join("wine/Programs")
    }

    fn icons(&self) -> PathBuf {
        self.home.join(".local/share/icons")
    }

    /// The Start menus: all users' (ProgramData), then each user's own (not Public's: it has none).
    fn start_menus(&self, s: &mut Scan) -> Vec<PathBuf> {
        let c = self.prefix.join("drive_c");
        let mut v = vec![c.join("ProgramData").join(START_MENU)];
        let users = c.join("users");
        match std::fs::read_dir(&users) {
            Ok(rd) => {
                let mut names: Vec<PathBuf> = rd.flatten().filter(|e| e.file_name() != "Public").map(|e| e.path()).collect();
                names.sort();
                v.extend(names.into_iter().map(|u| u.join("AppData/Roaming").join(START_MENU)));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => s.notes.push(format!("wine: {}: {e}", users.display())),
        }
        v
    }
}

/// A path's part under `root` as an id word: German-folded, `a-z0-9`, runs of anything else one `-`.
fn slug(rel: &Path) -> String {
    let mut out = String::new();
    for c in fold(&rel.with_extension("").to_string_lossy()).chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// A file `walk` found: its path under the folder walked, and its name without the extension.
struct Found {
    rel: PathBuf,
    name: String,
}

/// The files of `ext` under `dir` (sorted, `DEPTH` folders deep, links to folders not followed); every folder
/// read goes into `s.dirs` (a new shortcut folder is seen at once), a missing `dir` is watched by its nearest parent.
fn walk(dir: &Path, ext: &str, s: &mut Scan) -> Vec<Found> {
    if !dir.is_dir() {
        if let Some(w) = dir.ancestors().find(|d| d.is_dir())
            && !s.dirs.iter().any(|d| d == w)
        {
            s.dirs.push(w.to_path_buf());
        }
        return Vec::new();
    }
    let mut files = Vec::new();
    let mut todo = vec![(PathBuf::new(), 0)];
    while let Some((rel, depth)) = todo.pop() {
        let d = dir.join(&rel);
        s.dirs.push(d.clone());
        let rd = match std::fs::read_dir(&d) {
            Ok(rd) => rd,
            Err(e) => {
                s.notes.push(format!("wine: {}: {e}", d.display()));
                continue;
            }
        };
        for e in rd.flatten() {
            let (p, rel) = (e.path(), rel.join(e.file_name()));
            match e.file_type() {
                Ok(t) if t.is_dir() && depth < DEPTH => todo.push((rel, depth + 1)),
                Ok(t) if t.is_dir() => s.notes.push(format!("wine: {}: deeper than {DEPTH} folders, not read", p.display())),
                Ok(_) => {
                    if let Some(name) = p.file_stem()
                        && p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext))
                    {
                        files.push(Found { name: name.to_string_lossy().into_owned(), rel });
                    }
                }
                Err(err) => s.notes.push(format!("wine: {}: {err}", p.display())),
            }
        }
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    files
}

/// `env NAME=value … what`: the variables an Exec sets and the command after them (no variables without `env`).
fn env_split(exec: &[String]) -> (&[String], &[String]) {
    match exec.split_first() {
        Some((env, rest)) if env.rsplit('/').next() == Some("env") => rest.split_at(rest.iter().take_while(|w| w.contains('=')).count()),
        _ => (&[], exec),
    }
}

/// A menu entry's Exec as BitsOS starts it: Wine writes `env "WINEPREFIX=<prefix>" wine <what>`; the launcher
/// takes `<what>`, whatever Wine put there (a shortcut, `start …`), as it sets the prefix itself. Refused: another
/// prefix (or none: Wine's default folder), another variable, a program that is not Wine.
pub fn wine_exec(exec: &[String], prefix: &Path) -> Result<Vec<String>, String> {
    let (vars, cmd) = env_split(exec);
    if let Some((k, _)) = vars.iter().filter_map(|w| w.split_once('=')).find(|(k, _)| *k != "WINEPREFIX") {
        return Err(format!("its Exec sets {k}, which BitsOS's wine does not pass on"));
    }
    // Every variable is WINEPREFIX now; env takes the last one.
    match vars.last().and_then(|w| w.strip_prefix("WINEPREFIX=")) {
        None => return Err(format!("its Exec names no WINEPREFIX (Wine's default folder, not {})", prefix.display())),
        Some(v) if Path::new(v) != prefix => return Err(format!("its Windows folder is {v}, not {}", prefix.display())),
        Some(_) => {}
    }
    match cmd {
        [] => Err("its Exec starts nothing".into()),
        [w, ..] if w.rsplit('/').next() != Some("wine") => Err(format!("its Exec starts {w}, not wine")),
        [_] => Err("its Exec gives wine nothing to start".into()),
        [_, what @ ..] => Ok(std::iter::once(LAUNCHER.to_string()).chain(what.iter().cloned()).collect()),
    }
}

/// Wine's programs: the menu entries, then the shortcuts no entry has the name of.
pub fn entries(f: &Folders, s: &mut Scan) -> Vec<Entry> {
    let mut out = Vec::new();
    let menu = f.menu();
    for Found { rel, .. } in walk(&menu, "desktop", s) {
        let p = menu.join(&rel);
        let Some((id, mut d)) = read_as(&p, format!("wine-{}", slug(&rel)), &Source::Wine, s) else { continue };
        crate::pwin::entry::not_here(&d, &p, &Source::Wine, &mut s.notes);
        let exec = match wine_exec(&d.exec, &f.prefix) {
            Ok(e) => e,
            Err(why) => {
                s.notes.push(format!("{}: left out: {why}", p.display()));
                continue;
            }
        };
        if d.generic.is_empty() {
            d.generic = GENERIC.into();
        }
        d.keywords.extend(["windows".to_string(), "wine".to_string()]);
        let icon = find_icon(&d.icon, None, &[f.icons()], &[]);
        // Its MimeType comes along (entry_of): a Windows program takes the file by its Windows path.
        out.push(entry_of(id, d, exec, None, (Source::Wine, Some(desktop_id(&f.applications(), &p))), icon));
    }
    for menu in f.start_menus(s) {
        for Found { rel, name } in walk(&menu, "lnk", s) {
            if name.trim().is_empty() || out.iter().any(|e: &Entry| fold(&e.name) == fold(&name)) {
                continue;
            }
            out.push(shortcut(format!("wine-lnk-{}", slug(&rel)), name, &menu.join(&rel)));
        }
    }
    out
}

/// A Start menu shortcut without a menu entry, started as Wine's own menu entries start theirs (`wine <the .lnk>`,
/// its Linux path: Wine reads it). Its program stays in the start's process group, but the start itself ends at
/// once (Wine 11.22, 26.11.): with that, the window is no longer known as this start's. `start /wait` would not
/// help: it does not wait for a shortcut's program and gives it a session of its own (plan/notes/desk-offen.md).
fn shortcut(id: String, name: String, lnk: &Path) -> Entry {
    let exec = vec![LAUNCHER.to_string(), lnk.to_string_lossy().into_owned()];
    Entry {
        address: format!("programm/{id}"),
        id,
        generic: GENERIC.into(),
        comment: String::new(),
        keywords: vec!["windows".into(), "wine".into()],
        categories: Vec::new(),
        exec,
        terminal: false,
        icon: Icon::Fallback(letter(&name)),
        icon_note: "Windows shortcut: its icon comes with Wine's menu entry".into(),
        source: Source::Wine,
        wm_class: String::new(),
        name,
        mime_types: Vec::new(),
        desktop_ids: Vec::new(),
        file_exec: None,
        window: None,
    }
}

#[cfg(test)]
#[path = "library_wine_tests.rs"]
mod tests;

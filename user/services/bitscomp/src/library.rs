//! PK-L1a: the program library's index (plan/spec/program-library.md section 5): every program BitsOS can start, from
//! three sources in this order of precedence for one id: packages (`/apps/<prog>/current`, read through the
//! program's own root tree, D8), stick launchers (`/boot/BITSOS2/bin/*.desktop`, an entry only while its launcher
//! is there and executable) and the built-in ones (Terminal, Einstellungen); GM-6b adds a fourth, Steam's installed
//! games (library_steam.rs, through steamlib; sofa-mode.md 3.1, shown by both views); wave 53 a fifth, the Windows
//! programs Wine knows (library_wine.rs). It knows nothing of the views that show
//! it (the library overlay, PK-L1b; the sofa mode, GM-6: D9). Scans and icon decoding run on a thread of their own
//! (B4, library_worker.rs); inotify on the folders asks for a new scan, and the main loop swaps the new index in one
//! step.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::icon_png::{self, Argb};
pub use crate::library_search::{Searched, fold, letter, order, ranked};

/// The tile's icon side at 2560x1440 (board 96 px x 4/3, desktop.md §0 point 8).
pub const TILE: u32 = 128;
pub const STICK_BIN: &str = "/boot/BITSOS2/bin";
pub const APPS: &str = "/apps";
/// The scan's period where a folder cannot be watched (no inotify, or `/apps` not there yet).
pub const RESCAN: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Builtin,
    Stick,
    Package(String),
    /// GM-6b: one of Steam's installed games (library_steam.rs), with what the sofa mode shows of it.
    Steam(crate::library_steam::Steam),
    /// Wave 53: a Windows program Wine knows (its Start menu; library_wine.rs), started through Wine.
    Wine,
}

impl Source {
    pub fn word(&self) -> String {
        match self {
            Source::Builtin => "builtin".into(),
            Source::Stick => "stick".into(),
            Source::Package(p) => format!("package:{p}"),
            Source::Steam(g) => if g.proton { "steam:proton".into() } else { "steam".into() },
            Source::Wine => "wine".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Icon {
    /// The name's first letter on an accent square (drawn by PK-L1b's look code).
    Fallback(char),
    /// A PNG found and not decoded yet: the fallback is shown meanwhile.
    Pending(PathBuf),
    Image(PathBuf, Arc<Argb>),
}

impl PartialEq for Icon {
    fn eq(&self, o: &Icon) -> bool {
        match (self, o) {
            (Icon::Fallback(a), Icon::Fallback(b)) => a == b,
            (Icon::Pending(a), Icon::Pending(b)) => a == b,
            (Icon::Image(a, x), Icon::Image(b, y)) => a == b && Arc::ptr_eq(x, y),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub generic: String,
    pub comment: String,
    pub keywords: Vec<String>,
    pub categories: Vec<String>,
    /// What spawn starts; empty for bitscomp's own pages (Einstellungen: opened by its address).
    pub exec: Vec<String>,
    pub terminal: bool,
    pub icon: Icon,
    /// Why the fallback icon is shown (empty otherwise).
    pub icon_note: String,
    pub source: Source,
    /// `StartupWMClass`: the app_id of its windows where the address does not say it.
    pub wm_class: String,
    /// `programm/<id>` (Einstellungen: `einstellungen`), the one name favourites, recent list and address bar use.
    pub address: String,
    /// The `.desktop` file's MimeType (Desktop Entry 1.5): the types the file view's "Öffnen mit" offers it for
    /// (Georg 28.11.: only the library's programs, no scan of its own).
    pub mime_types: Vec<String>,
    /// The desktop file ids it was read from, a lower source's file of the same id included (the stick's
    /// `brave.desktop` for Brave's package): the names mimeapps.list gives it.
    pub desktop_ids: Vec<String>,
    /// How it opens a file; None where no `.desktop` Exec starts it (bitscomp's pages, Steam, Wine, a package's
    /// manifest program).
    pub file_exec: Option<FileExec>,
    /// FP-1: the program window its program may open (`X-BitsOS-Window` of a stick or package entry, pwin/entry.rs).
    pub window: Option<crate::pwin::entry::WindowOf>,
}

/// How a `.desktop` program opens files: `head` starts the program itself (bitsrun's view for a package, sh for a
/// stick launcher, the terminal around it for Terminal=true), the Exec `line`'s arguments after its program follow
/// with the file codes filled in (desktopentry's `exec_with`, in the file view's engine); `icon` and `location`
/// are what `%i` and `%k` stand for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileExec {
    pub head: Vec<String>,
    pub line: String,
    pub icon: String,
    pub location: String,
}

impl Entry {
    /// The name of the program the Exec line really starts: `env NAME=value prog` counts as `prog`,
    /// `/bin/sh LAUNCHER` as the launcher, `flatpak run APP` as the app id. Empty where that name says nothing
    /// about the program (an interpreter or wrapper such as java, python3, `sh -c`), so the launcher rule never
    /// takes an unrelated window of that name for this program's.
    pub fn program_name(&self) -> &str {
        fn base(s: &str) -> &str {
            s.rsplit('/').next().unwrap_or(s)
        }
        let mut words = self.exec.iter().map(String::as_str);
        let mut after_env = false;
        while let Some(w) = words.next() {
            let name = base(w);
            if name == "env" {
                after_env = true;
                continue;
            }
            if after_env && (w.starts_with('-') || w.split_once('=').is_some_and(|(k, _)| !k.is_empty())) {
                // `-u NAME` and `-C DIR` take the next word along.
                if matches!(w, "-u" | "--unset" | "-C" | "--chdir") {
                    words.next();
                }
                continue;
            }
            return match name {
                "sh" | "bash" | "dash" => match words.next() {
                    Some(s) if !s.starts_with('-') => specific(base(s)),
                    _ => "",
                },
                "flatpak" => words.skip_while(|s| *s == "run" || s.starts_with('-')).next().map_or("", specific),
                // A package: `bitsrun --exec PROG NAME` is PROG, `bitsrun NAME` the package.
                "bitsrun" => match (words.next(), words.next()) {
                    (Some("--exec"), Some(p)) => specific(base(p)),
                    (Some(n), _) if !n.starts_with('-') => specific(n),
                    _ => "",
                },
                _ => specific(name),
            };
        }
        ""
    }

    /// What spawn starts: `exec`, inside the terminal when the file says `Terminal=true` (foot runs a command
    /// given after its options). Its window carries the entry's id as app_id, so the launcher rule tells it
    /// apart from every other terminal window.
    pub fn argv(&self) -> Vec<String> {
        in_terminal(&self.id, self.terminal, &self.exec)
    }

    /// `ctl library`'s icon column.
    pub fn icon_state(&self) -> String {
        match &self.icon {
            Icon::Fallback(c) if self.icon_note.is_empty() => format!("fallback:{c}"),
            Icon::Fallback(c) => format!("fallback:{c} ({})", self.icon_note),
            Icon::Pending(p) => format!("pending:{}", p.display()),
            Icon::Image(p, a) => format!("png:{}x{}:{}", a.w, a.h, p.display()),
        }
    }

    /// Whether a window with `app_id` is this program's (the launcher rule, beside minimize.rs's `launches`): by
    /// its address, its `StartupWMClass` or (PK-L1b) the name of the program its Exec starts.
    pub fn owns(&self, app_id: &str) -> bool {
        let id = app_id.trim();
        let same = |s: &str| !s.is_empty() && s.eq_ignore_ascii_case(id);
        // GM-6b: a Steam game's Exec starts `steam`: Steam's own windows are not the game's (only its X11 class is).
        if matches!(self.source, Source::Steam(_)) {
            return crate::minimize::launches(&self.address, id) || same(&self.wm_class);
        }
        crate::minimize::launches(&self.address, id) || same(&self.wm_class) || same(self.program_name())
    }
}

/// `words` as started for entry `id`: inside the terminal when its file says `Terminal=true` (foot runs a command
/// given after its options, its window's app_id the entry's id).
fn in_terminal(id: &str, terminal: bool, words: &[String]) -> Vec<String> {
    if !terminal || words.is_empty() {
        return words.to_vec();
    }
    let foot = crate::terminal::TERMINAL.iter().map(|s| s.to_string());
    foot.chain([format!("--app-id={id}")]).chain(words.iter().cloned()).collect()
}

/// `name` unless it is an interpreter or wrapper whose windows belong to many programs.
fn specific(name: &str) -> &str {
    const GENERIC: &[&str] = &["env", "sh", "bash", "dash", "java", "node", "perl", "ruby", "mono", "dotnet", "flatpak",
        "foot", "footclient", "xdg-open", "gjs", "electron"];
    let generic = GENERIC.contains(&name) || ["python", "wine", "electron"].iter().any(|p| name.starts_with(p));
    if generic { "" } else { name }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Index {
    /// A-Z by name (German collation).
    pub entries: Vec<Entry>,
}

impl Index {
    /// The built-in programs alone (before the first scan, and the scan's third source).
    pub fn builtin() -> Index {
        let mut ix = Index { entries: builtin() };
        ix.entries.sort_by(|a, b| order(&a.name, &b.name).then_with(|| a.id.cmp(&b.id)));
        ix
    }

    pub fn by_address(&self, addr: &str) -> Option<&Entry> {
        let a = crate::address::normalise(addr);
        let word = a.strip_prefix("programm/").unwrap_or(&a);
        self.entries.iter().find(|e| e.address == a || e.id == word)
    }

    /// The entries `query` finds, best first (`ranked`). Empty: all, A-Z.
    pub fn matches(&self, query: &str) -> Vec<&Entry> {
        ranked(&self.entries, query, |e| Searched { name: &e.name, generic: &e.generic, keywords: &e.keywords, program: e.program_name() })
    }

    /// `ctl library` (and `ctl library search Q`): `id\tname\tsource\ticon-state\texec` per line.
    pub fn lines(entries: &[&Entry]) -> String {
        let mut out = String::new();
        for e in entries {
            let clean = |s: &str| s.replace(['\t', '\n'], " ");
            out.push_str(&format!("{}\t{}\t{}\t{}\t{}\n", e.id, clean(&e.name), e.source.word(), clean(&e.icon_state()), clean(&e.exec.join(" "))));
        }
        out
    }
}

fn builtin() -> Vec<Entry> {
    let base = |id: &str, name: &str, generic: &str, keywords: &[&str], exec: Vec<String>, address: &str, wm: &str| Entry {
        id: id.into(),
        name: name.into(),
        generic: generic.into(),
        comment: String::new(),
        keywords: keywords.iter().map(|k| k.to_string()).collect(),
        categories: Vec::new(),
        exec,
        terminal: false,
        icon: Icon::Fallback(letter(name)),
        icon_note: String::new(),
        source: Source::Builtin,
        wm_class: wm.into(),
        address: address.into(),
        mime_types: Vec::new(),
        desktop_ids: Vec::new(),
        file_exec: None,
        window: None,
    };
    vec![
        base("terminal", "Terminal", "Befehlszeile", &["foot", "shell", "konsole"],
            crate::terminal::TERMINAL.iter().map(|s| s.to_string()).collect(), "programm/terminal", "foot"),
        base("einstellungen", "Einstellungen", "Einstellungen", &["settings", "optionen", "aussehen"], Vec::new(), "einstellungen", ""),
        // GM-6a: the sofa mode (sofa-mode.md §5), opened by its address like Einstellungen.
        base("sofa-modus", "Sofa-Modus", "Fernseher und Gamepad", &["sofa", "tv", "gamepad", "big picture"], Vec::new(), crate::address::SOFA, ""),
        // SYS-A: the program "System" (overview, measurements, task manager), opened by its address.
        base("system", "System", "Systemübersicht und Taskmanager", &["taskmanager", "prozesse", "leistung", "systemmonitor", "geräte"], Vec::new(), crate::sys_view::ADDRESS, crate::sys_view::APP_ID),
        // Wave 60 and 61: the file view, opened by its address in the room's look and named as that look (`name_in`).
        base(EXPLORER_ID, crate::files_text::EXPLORER, "Dateien und Laufwerke", &["explorer", "dateien", "ordner", "laufwerke", "dieser pc", "files"], Vec::new(), crate::page_kind::FILES, crate::page_kind::FILES_ID),
    ]
}

/// The file view's library entry.
pub const EXPLORER_ID: &str = "datei-explorer";

/// Entry `e`'s name in a room of `room`'s kind: the file view is "Dateien" in a BitsOS room and "Datei-Explorer"
/// in a Windows room (one program, the room's look: files_page::name_in), every other entry its own name.
pub fn name_in(e: &Entry, room: crate::room::RoomKind) -> String {
    if e.id == EXPLORER_ID { crate::files_page::name_in(room).to_string() } else { e.name.clone() }
}

/// Where the sources are (tests point them at fake folders).
#[derive(Clone, Debug)]
pub struct Roots {
    pub bin: PathBuf,
    pub apps: PathBuf,
    /// The PATH `TryExec` is looked up in.
    pub path: String,
    /// GM-6b: Steam's root (None: no Steam source).
    pub steam: Option<PathBuf>,
    /// Wave 53: where Wine keeps its menu entries and its Start menu (None: no Wine source).
    pub wine: Option<crate::library_wine::Folders>,
}

impl Roots {
    /// The real places.
    pub fn system() -> Roots {
        Roots {
            bin: PathBuf::from(STICK_BIN),
            apps: PathBuf::from(APPS),
            // No PATH: no bare program name is found.
            path: crate::report::env("PATH").unwrap_or_default(),
            steam: Some(PathBuf::from(steamlib::STEAM_ROOT)),
            wine: Some(crate::library_wine::Folders::system()),
        }
    }
}

/// One scan's result: the entries (icons still `Pending`), what was refused or left out and why, and the folders
/// to watch.
#[derive(Debug, Default)]
pub struct Scan {
    pub index: Index,
    pub notes: Vec<String>,
    pub dirs: Vec<PathBuf>,
    /// Ids a source's `Hidden=true` file deletes (the spec's meaning): a lower source's entry of that id goes too.
    pub hidden: Vec<(String, Source)>,
}

/// A source's precedence for one id (lower wins).
fn rank(s: &Source) -> u8 {
    match s {
        Source::Package(_) => 0,
        Source::Stick => 1,
        Source::Builtin => 2,
        Source::Steam(_) => 3,
        Source::Wine => 4,
    }
}

/// Reads a file of at most `max` bytes (`fs::metadata` first: a symlink loop or a folder is refused, not read).
pub fn read_bounded(p: &Path, max: u64) -> Result<Vec<u8>, String> {
    let m = std::fs::metadata(p).map_err(|e| e.to_string())?;
    if !m.is_file() {
        return Err("not a file".into());
    }
    if m.len() > max {
        return Err(format!("larger than {} KiB", max / 1024));
    }
    let mut v = Vec::new();
    std::fs::File::open(p).and_then(|f| f.take(max + 1).read_to_end(&mut v)).map_err(|e| e.to_string())?;
    if v.len() as u64 > max {
        return Err(format!("larger than {} KiB", max / 1024));
    }
    Ok(v)
}

/// The sorted `*.<ext>` files of `dir` (none if it is missing).
fn files_with(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == ext)).collect();
    v.sort();
    v
}

/// Looks for `icon` per the Icon Theme spec, simplified: an absolute path; hicolor's `<n>x<n>/apps/<icon>.png`
/// under each of `themes` (the smallest n >= `TILE`, else the largest); `pixmaps/<icon>.png`. Err: the fallback's
/// reason.
pub fn find_icon(icon: &str, abs_root: Option<&Path>, themes: &[PathBuf], pixmaps: &[PathBuf]) -> Result<PathBuf, String> {
    if icon.is_empty() {
        return Err("no Icon".into());
    }
    if icon.starts_with('/') {
        let p = abs_root.map_or_else(|| PathBuf::from(icon), |r| r.join(icon.trim_start_matches('/')));
        return match p.extension().and_then(|x| x.to_str()) {
            Some("svg") => Err("SVG only".into()),
            Some("xpm") => Err("XPM only (not read)".into()),
            _ => Ok(p),
        };
    }
    // A name with its extension (legacy, common for pixmaps): looked up by the bare name.
    let icon = [".png", ".svg", ".xpm"].iter().find_map(|x| icon.strip_suffix(x)).filter(|b| !b.is_empty()).unwrap_or(icon);
    if icon.contains('/') || icon == "." || icon == ".." {
        return Err(format!("Icon {icon:?} is neither a name nor an absolute path"));
    }
    let mut sizes: Vec<(u32, PathBuf)> = Vec::new();
    let (mut svg, mut xpm) = (false, false);
    for t in themes {
        let hicolor = t.join("hicolor");
        let Ok(rd) = std::fs::read_dir(&hicolor) else { continue };
        for d in rd.flatten() {
            let name = d.file_name().to_string_lossy().into_owned();
            if name == "scalable" {
                svg |= d.path().join("apps").join(format!("{icon}.svg")).exists();
                continue;
            }
            let Some((a, b)) = name.split_once('x') else { continue };
            let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) else { continue };
            let p = d.path().join("apps").join(format!("{icon}.png"));
            if a == b && p.exists() {
                sizes.push((a, p));
            }
        }
    }
    sizes.sort();
    if let Some((_, p)) = sizes.iter().find(|(n, _)| *n >= TILE).or(sizes.last()) {
        return Ok(p.clone());
    }
    for d in pixmaps {
        let p = d.join(format!("{icon}.png"));
        // symlink_metadata: a link loop is found here and refused by the decoder's metadata check, with its reason.
        if p.symlink_metadata().is_ok() {
            return Ok(p);
        }
        svg |= d.join(format!("{icon}.svg")).exists();
        xpm |= d.join(format!("{icon}.xpm")).exists();
    }
    Err(if svg {
        "SVG only".into()
    } else if xpm {
        "XPM only (not read)".into()
    } else {
        format!("no PNG for {icon}")
    })
}

/// Builds the index: packages, stick launchers, built-in, Steam's games, Wine's programs; a later source's id that an earlier one has is dropped.
/// `exe` says whether a file is an executable (spawn.rs's `executable`; tests pass their own).
pub fn scan(roots: &Roots, exe: &dyn Fn(&Path) -> bool) -> Scan {
    let mut s = Scan::default();
    let mut all: Vec<Entry> = Vec::new();
    s.dirs.push(roots.apps.clone());
    packages(roots, exe, &mut all, &mut s);
    s.dirs.push(roots.bin.clone());
    stick(roots, exe, &mut all, &mut s);
    all.extend(builtin());
    if let Some(root) = &roots.steam {
        // The games start through the Steam launcher the stick entry runs (`/bin/sh .../steam`), else `steam`.
        let launcher = all.iter().find(|e| e.id == "steam" && !e.exec.is_empty()).map_or_else(|| vec!["steam".to_string()], |e| e.exec.clone());
        all.extend(crate::library_steam::entries(root, &launcher, &mut s));
    }
    if let Some(w) = &roots.wine {
        all.extend(crate::library_wine::entries(w, &mut s));
    }
    let mut seen: HashMap<String, Source> = HashMap::new();
    for e in all {
        if let Some((_, by)) = s.hidden.iter().find(|(id, by)| *id == e.id && rank(by) < rank(&e.source)) {
            s.notes.push(format!("{} from {} left out: Hidden=true in {}", e.id, e.source.word(), by.word()));
            continue;
        }
        if let Some(winner) = seen.get(&e.id) {
            s.notes.push(format!("{} from {} wins over {}", e.id, winner.word(), e.source.word()));
            // mimeapps.list may name the program by the lower source's file (Brave's stick launcher).
            if let Some(w) = s.index.entries.iter_mut().find(|w| w.id == e.id) {
                for d in e.desktop_ids {
                    if !w.desktop_ids.contains(&d) {
                        w.desktop_ids.push(d);
                    }
                }
            }
            continue;
        }
        seen.insert(e.id.clone(), e.source.clone());
        s.index.entries.push(e);
    }
    s.index.entries.sort_by(|a, b| order(&a.name, &b.name).then_with(|| a.id.cmp(&b.id)));
    s
}

/// The desktop file id of the `.desktop` file `p` found under the folder `apps` (Desktop Entry spec, "Desktop
/// File ID", as gio has it): its path below that folder, each `/` a `-`; `applications/wine/Programs/x.desktop`
/// is `wine-Programs-x.desktop`. The stick's launchers lie in one folder that stands for its `applications`
/// (LO-1) and is read flat (`files_with`, no subfolders today), so their ids are their file names. Every scan
/// joins the file it found to the folder it read, so `p` always lies below `apps`.
pub fn desktop_id(apps: &Path, p: &Path) -> String {
    let rel = p.strip_prefix(apps).expect("a scan finds each .desktop file below the folder it reads");
    rel.to_string_lossy().replace('/', "-")
}

/// An entry of a parsed `.desktop` file, its icon looked up (not decoded yet); `head` starts its program alone
/// where its Exec can open files (`FileExec`); its desktop file id from `desktop_id`, none for a package's program
/// without a `.desktop` file.
pub fn entry_of(id: String, d: desktopentry::DesktopEntry, exec: Vec<String>, head: Option<Vec<String>>, (source, file_id): (Source, Option<String>), icon: Result<PathBuf, String>) -> Entry {
    let (icon, note) = match icon {
        Ok(p) => (Icon::Pending(p), String::new()),
        Err(why) => (Icon::Fallback(letter(&d.name)), why),
    };
    let file_exec = head.map(|h| FileExec { head: in_terminal(&id, d.terminal, &h), line: d.exec_line.clone(), icon: d.icon.clone(), location: d.location.clone() });
    Entry {
        address: format!("programm/{id}"),
        id,
        generic: d.generic,
        comment: d.comment,
        keywords: d.keywords,
        categories: d.categories,
        exec,
        terminal: d.terminal,
        icon,
        icon_note: note,
        source,
        wm_class: d.wm_class,
        name: d.name,
        mime_types: d.mime_types,
        desktop_ids: file_id.into_iter().collect(),
        file_exec,
        window: None,
    }
}

/// A desktop file id as an address word: lower case, `a-z0-9._-` only.
fn id_of(p: &Path) -> Option<String> {
    let stem = p.file_stem()?.to_string_lossy().to_lowercase();
    (!stem.is_empty() && stem.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))).then_some(stem)
}

/// Reads and parses one `.desktop` file; None (with a note) when it is refused or not shown.
fn read_entry(p: &Path, source: &Source, s: &mut Scan) -> Option<(String, desktopentry::DesktopEntry)> {
    let Some(id) = id_of(p) else {
        s.notes.push(format!("{}: refused: a file name that is no address word", p.display()));
        return None;
    };
    read_as(p, id, source, s)
}

/// Reads and parses one `.desktop` file under the id `id` (a source that makes its own ids: Wine's, wave 53).
pub fn read_as(p: &Path, id: String, source: &Source, s: &mut Scan) -> Option<(String, desktopentry::DesktopEntry)> {
    let notes = &mut s.notes;
    let d = read_bounded(p, desktopentry::MAX_BYTES as u64).and_then(|b| desktopentry::parse(&b, &p.to_string_lossy()));
    if let Ok(d) = &d {
        notes.extend(d.warnings.iter().map(|w| format!("{}: {w}", p.display())));
    }
    match d {
        Err(e) => {
            notes.push(format!("{}: refused: {e}", p.display()));
            None
        }
        Ok(d) => match d.not_shown() {
            Some(why) => {
                notes.push(format!("{}: not shown: {why}", p.display()));
                if d.hidden {
                    s.hidden.push((id, source.clone()));
                }
                None
            }
            None => Some((id, d)),
        },
    }
}

fn stick(roots: &Roots, exe: &dyn Fn(&Path) -> bool, out: &mut Vec<Entry>, s: &mut Scan) {
    for p in files_with(&roots.bin, "desktop") {
        let Some((id, d)) = read_entry(&p, &Source::Stick, s) else { continue };
        // A stick file names its launcher without a path: it is started through sh from the bin folder (LO-1);
        // the Exec's arguments follow the launcher.
        let head = match desktopentry::stick_argv(&roots.bin, program(&d.exec), exe) {
            Ok(argv) => argv,
            Err(why) => {
                s.notes.push(format!("{}: left out: {why}", p.display()));
                continue;
            }
        };
        let exec = with_args(&head, &d.exec);
        if !d.try_exec.is_empty() && !crate::spawn::found(&d.try_exec, &format!("{}:{}", roots.path, roots.bin.display()), exe) {
            s.notes.push(format!("{}: left out: TryExec {} not found", p.display(), d.try_exec));
            continue;
        }
        let icon = find_icon(&d.icon, None, &[], std::slice::from_ref(&roots.bin));
        let window = crate::pwin::entry::window_of(&id, &d, &p, &roots.bin, &mut s.notes);
        out.push(Entry { window, ..entry_of(id, d, exec, Some(head), (Source::Stick, Some(desktop_id(&roots.bin, &p))), icon) });
    }
}

/// Packages: each `/apps/<prog>/current`, read through its root tree (`current/root` from format 2 on, else
/// `current`): its `usr/share/applications/*.desktop`, else the manifest's top-level `program`.
fn packages(roots: &Roots, exe: &dyn Fn(&Path) -> bool, out: &mut Vec<Entry>, s: &mut Scan) {
    // No /apps (before PK-0) is no package; another failure is reported once.
    let Some(rd) = crate::report::text::found(&roots.apps, std::fs::read_dir(&roots.apps)) else { return };
    let mut progs: Vec<PathBuf> = rd.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    progs.sort();
    for dir in progs {
        s.dirs.push(dir.clone());
        let pkg = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let cur = dir.join("current");
        if !cur.is_dir() {
            continue;
        }
        let root = desktopentry::package_root(&cur);
        let share = root.join("usr/share");
        let mut any = false;
        for p in files_with(&share.join("applications"), "desktop") {
            let Some((id, d)) = read_entry(&p, &Source::Package(pkg.clone()), s) else { continue };
            let id = crate::library_twin::package_id(id);
            let head = match desktopentry::package_argv(&root, &pkg, program(&d.exec), exe) {
                Ok(argv) => argv,
                Err(why) => {
                    s.notes.push(format!("{}: left out: {why}", p.display()));
                    continue;
                }
            };
            let exec = with_args(&head, &d.exec);
            if !d.try_exec.is_empty()
                && let Err(why) = desktopentry::in_root(&root, &d.try_exec, exe)
            {
                s.notes.push(format!("{}: left out: TryExec {why}", p.display()));
                continue;
            }
            let icon = find_icon(&d.icon, Some(&root), &[share.join("icons")], &[share.join("pixmaps")]);
            let at = crate::pwin::entry::PackageAt { name: &pkg, root: &root, dir: &dir };
            let window = crate::pwin::entry::package_window(&at, &id, &d, &p, exe, &mut s.notes);
            out.push(Entry { window, ..entry_of(id, d, exec, Some(head), (Source::Package(pkg.clone()), Some(desktop_id(&share.join("applications"), &p))), icon) });
            any = true;
        }
        if !any && let Some(prog) = manifest_program(&cur.join("manifest.toml")) {
            match manifest_exe(&cur, &root, &prog, exe) {
                Ok(()) => {
                    let d = desktopentry::DesktopEntry { name: capitalised(&pkg), ..Default::default() };
                    out.push(entry_of(pkg.clone(), d, vec![BITSRUN.to_string(), pkg.clone()], None, (Source::Package(pkg.clone()), None), Err("no .desktop file".into())));
                }
                Err(why) => s.notes.push(format!("{}: left out: program {why}", cur.display())),
            }
        }
    }
}

/// An Exec's program word alone (none for an empty Exec, which the launch helpers refuse).
fn program(exec: &[String]) -> &[String] {
    &exec[..exec.len().min(1)]
}

/// What starts the program (`head`) with the Exec's own arguments after it.
fn with_args(head: &[String], exec: &[String]) -> Vec<String> {
    head.iter().chain(exec.iter().skip(1)).cloned().collect()
}

/// Whether the manifest's `program` (relative to the generation `cur`, `root/...` in a format-2 tree as bitsrun reads
/// it) is an executable of the package, its links followed inside the root.
fn manifest_exe(cur: &Path, root: &Path, prog: &str, exe: &dyn Fn(&Path) -> bool) -> Result<(), String> {
    if prog.starts_with('/') || prog.split('/').any(|c| c == "..") {
        return Err(format!("{prog} is not a path inside the package"));
    }
    let rel = if root != cur { prog.strip_prefix("root/").unwrap_or(prog) } else { prog };
    let real = desktopentry::resolve(root, rel).map_err(|why| why.why(prog))?;
    if exe(&real) { Ok(()) } else { Err(format!("{prog} is not an executable of the package")) }
}

/// bitsrun (PK-3): starts an installed program in its own view; every package entry goes through it.
pub use desktopentry::BITSRUN;

/// The top-level `program = "..."` of a manifest.toml (PACKAGES.md §2; before the first `[[` header).
fn manifest_program(p: &Path) -> Option<String> {
    // No manifest is no program; one that cannot be read or is no text is reported once per path.
    let read = read_bounded(p, 1024 * 1024).and_then(|t| String::from_utf8(t).map_err(|e| e.to_string()));
    let text = match read {
        Ok(t) => {
            crate::report::text::works(&p.to_string_lossy());
            t
        }
        Err(why) => {
            if p.exists() {
                crate::report::text::failed(&p.to_string_lossy(), &why);
            }
            return None;
        }
    };
    for l in text.lines() {
        let l = l.trim();
        if l.starts_with("[[") {
            break;
        }
        if let Some((k, v)) = l.split_once('=')
            && k.trim() == "program"
        {
            let v = v.trim();
            return v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\''))).map(String::from);
        }
    }
    None
}

fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// Icons decoded so far, by file and its change time and size (a rescan decodes only what changed).
#[derive(Default)]
pub struct IconCache {
    map: HashMap<(PathBuf, Option<SystemTime>, u64), Result<Arc<Argb>, String>>,
}

impl IconCache {
    pub fn load(&mut self, p: &Path) -> Result<Arc<Argb>, String> {
        let m = std::fs::metadata(p).map_err(|e| e.to_string())?;
        // A file system without change times keys by path and size alone.
        let key = (p.to_path_buf(), m.modified().ok(), m.len());
        if let Some(r) = self.map.get(&key) {
            return r.clone();
        }
        let r = read_bounded(p, icon_png::MAX_FILE).and_then(|b| icon_png::decode(&b)).map(|img| Arc::new(icon_png::to_tile(&img, TILE)));
        self.map.retain(|k, _| k.0 != key.0);
        self.map.insert(key, r.clone());
        r
    }

    /// Forgets the icons no entry of `ix` uses any more (a removed program's icon is not kept for the session).
    pub fn keep_used(&mut self, ix: &Index) {
        let used: HashSet<&Path> = ix.entries.iter().filter_map(|e| match &e.icon {
            Icon::Pending(p) | Icon::Image(p, _) => Some(p.as_path()),
            Icon::Fallback(_) => None,
        }).collect();
        self.map.retain(|k, _| used.contains(k.0.as_path()));
    }
}

/// Decodes every `Pending` icon; a failed one becomes the fallback with its reason.
pub fn decode_icons(ix: &mut Index, cache: &mut IconCache, notes: &mut Vec<String>) {
    for e in &mut ix.entries {
        if let Icon::Pending(p) = &e.icon {
            let p = p.clone();
            match cache.load(&p) {
                Ok(img) => e.icon = Icon::Image(p, img),
                Err(why) => {
                    notes.push(format!("{}: icon {}: fallback: {why}", e.id, p.display()));
                    e.icon = Icon::Fallback(letter(&e.name));
                    e.icon_note = why;
                }
            }
        }
    }
}

pub use crate::library_worker::start;

#[cfg(test)]
#[path = "library_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "library_mime_tests.rs"]
pub(crate) mod mime_tests;

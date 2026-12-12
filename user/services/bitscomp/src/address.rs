//! The address bar (plan/spec/desktop.md §1a, WY-5): it shows the selected tab's address; a click (or Ctrl+Alt+L)
//! makes it editable, and Enter opens what BitsOS can open today: `programm/terminal` (also `terminal`, `foot`,
//! `app/terminal`) starts foot, `programm/writer`, `programm/calc`, `programm/impress`, `programm/draw` and
//! `programm/libreoffice` (also without `programm/`) start LibreOffice from the stick (LO-1, its launcher
//! `\BITSOS2\bin\libreoffice`), `einstellungen/...` opens bitscomp's settings page (`page`, WY-5b), a web
//! address is noted as not available yet. Enter and Alt+Enter open in a new tab of the focused stack (a tab cannot
//! navigate yet: there is no address layer below it), Ctrl+Enter in a new tile.

use std::time::Duration;

use smithay::input::keyboard::{Keycode, Keysym, ModifiersState};

use crate::state::{App, KEY_REPEAT};

/// A key held while the address bar is edited. No client sees these keys, and Wayland leaves the repeat to the
/// client (the evdev and winit back ends drop the kernel's soft repeat), so bitscomp repeats them itself, at the
/// keyboard's repeat_info (KEY_REPEAT): BackSpace held deletes on, as in every other text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub code: Keycode,
    pub sym: Keysym,
    pub mods: ModifiersState,
    /// When it repeats next (`pacer` time).
    pub at: Duration,
    /// Where the press came from (R8c): its repeats are that input's, whatever event came since.
    pub origin: crate::input::Origin,
}

/// Enter and Esc end the editing, modifiers do nothing by themselves: these never repeat.
pub fn repeats(sym: Keysym) -> bool {
    !sym.is_modifier_key() && !matches!(sym, Keysym::Return | Keysym::KP_Enter | Keysym::Escape)
}

pub fn repeat_every() -> Duration {
    Duration::from_secs(1) / KEY_REPEAT.rate.max(1) as u32
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edit {
    pub text: String,
    /// Cursor position in characters.
    pub cursor: usize,
    /// The suggestion chosen with the arrow keys.
    pub pick: Option<usize>,
    /// The tile whose own bar is edited (`theme.layout.address_bar = tile`); `None`: the top bar.
    pub tile: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Open {
    Terminal,
    /// GM-6a: the sofa mode (`sofa/`).
    Sofa,
    /// LO-1: LibreOffice with one of its modules.
    Office(Office),
    /// A key prefix of the settings registry.
    Settings(String),
    /// PK-7a: the "Programme" page (`programme/`, `apps/`) and its tab or program.
    Programme(String),
    /// SYS-A: the program "System" (`system`, `system/<tab>`).
    System(String),
    Web(String),
    /// CRASHDISK: the newest crash record in a terminal.
    Crash,
    /// Wave 53: a Windows program or installer (`/data/setup.exe`, `.msi`), started through Wine; the path as typed.
    Windows(String),
    /// Wave 60: the file view (`dateien`), or a place for it as typed (a drive path `D:\Bilder`, its case kept).
    Files(Option<String>),
    Unknown(String),
}

/// LO-1: LibreOffice's modules, as the launcher names them (`libreoffice writer`); `Start` is its start centre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Office {
    Start,
    Writer,
    Calc,
    Impress,
    Draw,
}

/// LO-1: LibreOffice's launcher on the stick (manifest `stick libreoffice`), started through sh as Brave's is.
pub const OFFICE_LAUNCHER: &str = "/boot/BITSOS2/bin/libreoffice";

impl Office {
    const ALL: [(Office, &'static str); 5] =
        [(Office::Start, "libreoffice"), (Office::Writer, "writer"), (Office::Calc, "calc"), (Office::Impress, "impress"), (Office::Draw, "draw")];

    /// The address word (`programm/<word>`), also the launcher's module word.
    pub fn word(self) -> &'static str {
        Self::ALL.iter().find(|(o, _)| *o == self).map_or("libreoffice", |(_, w)| w)
    }

    fn of_word(w: &str) -> Option<Office> {
        Self::ALL.iter().find(|(_, x)| *x == w).map(|(o, _)| *o)
    }

    /// The argv bitscomp starts it with.
    pub fn argv(self) -> Vec<String> {
        let mut v = vec!["/bin/sh".to_string(), OFFICE_LAUNCHER.to_string()];
        if self != Office::Start {
            v.push(self.word().into());
        }
        v
    }

    /// The module of a LibreOffice window's app_id (GTK 3 sets `libreoffice-<module>`).
    fn of_app_id(id: &str) -> Option<Office> {
        match id {
            "libreoffice" | "soffice" | "libreoffice-startcenter" => Some(Office::Start),
            _ => id.strip_prefix("libreoffice-").and_then(Office::of_word).filter(|o| *o != Office::Start),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Where {
    Tab,
    Tile,
}

/// German address words; the English short forms resolve to the same thing (desktop.md §1a).
/// GM-6a: the sofa mode's address (the library's built-in tile has it).
pub const SOFA: &str = "sofa/";

pub fn normalise(addr: &str) -> String {
    let a = addr.trim().to_lowercase();
    for (en, de) in [("app/", "programm/"), ("apps/", "programme/"), ("settings/", "einstellungen/"), ("docs/", "dokumente/"), ("device/", "geraet/"), ("context/", "kontext/")] {
        if let Some(rest) = a.strip_prefix(en) {
            return format!("{de}{rest}");
        }
    }
    match a.as_str() {
        "settings" => "einstellungen".into(),
        "apps" => "programme".into(),
        // DB4: the page "Was BitsOS über dich gelernt hat".
        "gelernt" | "gelernt/" => crate::gelernt::ADDRESS.into(),
        // DB2: the page "Wer hat was gemacht" lives in the settings window.
        "werhatwas" | "wer-hat-was" | "werhatwas/" => crate::werhatwas::ADDRESS.into(),
        // UPDATE: the page "Aktualisieren" lives in the settings window.
        "aktualisieren" | "aktualisieren/" | "update" => crate::update_page::ADDRESS.into(),
        // Wave 70 (TB): the page "Fernseher-Sperre" lives in the settings window.
        "fernseher-sperre" | "fernseher-sperre/" => crate::tv_page::ADDRESS.into(),
        // DB5b: the page "Durchblick" is its group of the settings page.
        "durchblick" | "durchblick/" => format!("einstellungen/{}", crate::db_settings::GROUP),
        _ => a,
    }
}

pub fn resolve(addr: &str) -> Open {
    if crate::room::windows_file(addr) {
        return Open::Windows(addr.trim().into());
    }
    if crate::room::drive_path(addr) {
        return Open::Files(Some(addr.trim().into()));
    }
    let a = normalise(addr);
    match a.as_str() {
        "terminal" | "foot" | "programm/terminal" | "programm/foot" => return Open::Terminal,
        crate::page_kind::FILES | "datei-explorer" | "explorer" => return Open::Files(None),
        "einstellungen" => return Open::Settings(String::new()),
        "programme" => return Open::Programme(String::new()),
        "sofa" | SOFA | "sofa-modus" | "programm/sofa-modus" => return Open::Sofa,
        "absturz" | "absturz/" | "absturzbericht" | "crash" => return Open::Crash,
        _ => {}
    }
    if let Some(o) = Office::of_word(a.strip_prefix("programm/").unwrap_or(&a)) {
        return Open::Office(o);
    }
    if let Some(rest) = a.strip_prefix("programme/") {
        return Open::Programme(rest.trim_matches('/').to_string());
    }
    if crate::sys_view::tab_of(&a).is_some() {
        return Open::System(a);
    }
    if let Some(rest) = a.strip_prefix("einstellungen/") {
        // German words for the keys (`aussehen/akzent` = theme.accent); other paths are key prefixes.
        return Open::Settings(crate::page::prefix_of(rest));
    }
    let web = a.starts_with("http://") || a.starts_with("https://") || a.starts_with("www.")
        || (!a.contains('/') && !a.contains(' ') && a.contains('.'))
        || a.split('/').next().is_some_and(|h| h.contains('.') && !h.starts_with('.'));
    if web { Open::Web(addr.trim().into()) } else { Open::Unknown(addr.trim().into()) }
}

/// The address of a window: its program (`programm/terminal` for foot).
pub fn of_window(app_id: &str) -> String {
    let id = app_id.trim().to_lowercase();
    match id.as_str() {
        "" => "programm/fenster".into(),
        "foot" | "footclient" => "programm/terminal".into(),
        _ => match Office::of_app_id(&id) {
            Some(o) => format!("programm/{}", o.word()),
            None => format!("programm/{id}"),
        },
    }
}

impl Edit {
    fn byte(&self, chars: usize) -> usize {
        self.text.char_indices().nth(chars).map_or(self.text.len(), |(b, _)| b)
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn insert(&mut self, c: char) {
        let b = self.byte(self.cursor);
        self.text.insert(b, c);
        self.cursor += 1;
        self.pick = None;
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let b = self.byte(self.cursor - 1);
            self.text.remove(b);
            self.cursor -= 1;
            self.pick = None;
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.len() {
            let b = self.byte(self.cursor);
            self.text.remove(b);
            self.pick = None;
        }
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.len());
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.len();
    }

    /// The text before the cursor (where the cursor line is drawn).
    pub fn before(&self) -> &str {
        &self.text[..self.byte(self.cursor)]
    }
}

impl App {
    /// The address the top bar shows: the selected tab's (the focused window's).
    pub fn shown_address(&self) -> Option<String> {
        self.ws.focused().map(|w| self.shown_address_of(w))
    }

    /// The address of tile `t`'s shown page.
    pub fn tile_address(&self, t: usize) -> Option<String> {
        let tile = self.ws.tiles.get(t)?;
        Some(self.shown_address_of(tile.stack.get(tile.top)?))
    }

    pub fn address_begin(&mut self, tile: Option<usize>) {
        let text = match tile {
            Some(t) => self.tile_address(t),
            None if self.theme.layout.address_top => self.shown_address(),
            None => None,
        }
        .unwrap_or_default();
        let cursor = text.chars().count();
        self.page_edit_end();
        self.assist_blur();
        self.desk.edit = Some(Edit { text, cursor, pick: None, tile });
        self.menu = None;
        self.chrome_dirty();
    }

    pub fn address_end(&mut self) {
        self.desk.held = None;
        if self.desk.edit.take().is_some() {
            self.chrome_dirty();
        }
    }

    /// A key went down while editing: it repeats after the delay while held (a new key replaces it). A paste
    /// does not repeat (GPY-PASTE: a held Ctrl+V would put the text in again and again).
    pub fn address_hold(&mut self, code: Keycode, sym: Keysym, mods: ModifiersState) {
        if (self.feld.open || self.desk.edit.is_some() || self.page_edit_pid().is_some() || self.assist_takes_keys()) && repeats(sym) && !crate::clip_read::is_paste(sym, &mods) {
            let at = crate::pacer::now() + Duration::from_millis(KEY_REPEAT.delay_ms.max(0) as u64);
            self.desk.held = Some(Held { code, sym, mods, at, origin: self.input_origin });
        }
    }

    pub fn address_release(&mut self, code: Keycode) {
        if self.desk.held.is_some_and(|h| h.code == code) {
            self.desk.held = None;
        }
    }

    pub fn repeat_due(&self) -> Option<Duration> {
        self.desk.held.map(|h| h.at)
    }

    /// Repeats the held key when due; a stalled loop does not catch up in a burst.
    pub fn repeat_tick(&mut self, now: Duration) {
        let Some(mut h) = self.desk.held else { return };
        let page = self.page_edit_pid();
        let assist = self.assist_takes_keys();
        let feld = self.feld.open;
        if !feld && self.desk.edit.is_none() && page.is_none() && !assist {
            self.desk.held = None;
            return;
        }
        if now < h.at {
            return;
        }
        h.at = (h.at + repeat_every()).max(now);
        self.desk.held = Some(h);
        // The repeat is handled as input of its press's origin (a page's field reads `input_origin`).
        let latest = std::mem::replace(&mut self.input_origin, h.origin);
        match page {
            _ if feld => {
                self.feld_key(h.sym, &h.mods);
            }
            Some(pid) if self.desk.edit.is_none() => self.page_key(pid, h.sym, &h.mods),
            None if self.desk.edit.is_none() && assist => self.assist_key(h.sym, &h.mods, h.origin),
            _ => self.address_key(h.sym, &h.mods),
        }
        self.input_origin = latest;
    }

    /// A key while the address bar is edited; every key stays with bitscomp then.
    pub fn address_key(&mut self, sym: Keysym, mods: &ModifiersState) {
        let rows = self.suggestions();
        let n = rows.len();
        let Some(e) = self.desk.edit.as_mut() else { return };
        match sym {
            Keysym::Escape => return self.address_end(),
            Keysym::Return | Keysym::KP_Enter => {
                let text = match e.pick {
                    Some(i) => rows.get(i).map(|r| r.addr.clone()).unwrap_or_else(|| e.text.clone()),
                    None => e.text.clone(),
                };
                let tile = e.tile;
                let w = if mods.ctrl { Where::Tile } else { Where::Tab };
                self.address_end();
                self.habit_pick("address", &text);
                self.open_address(&text, w, tile);
                return;
            }
            Keysym::BackSpace => e.backspace(),
            Keysym::Delete | Keysym::KP_Delete => e.delete(),
            Keysym::Left | Keysym::KP_Left => e.left(),
            Keysym::Right | Keysym::KP_Right => e.right(),
            Keysym::Home | Keysym::KP_Home => e.home(),
            Keysym::End | Keysym::KP_End => e.end(),
            Keysym::Down | Keysym::KP_Down if n > 0 => e.pick = Some(e.pick.map_or(0, |p| (p + 1) % n)),
            Keysym::Up | Keysym::KP_Up if n > 0 => e.pick = Some(e.pick.map_or(n - 1, |p| (p + n - 1) % n)),
            _ => match sym.key_char() {
                Some(c) if !c.is_control() && !mods.ctrl && !mods.logo => e.insert(c),
                _ => return,
            },
        }
        self.chrome_dirty();
    }

    /// Opens `addr` (see the module comment); `tile` is the tile whose own bar it came from. A program that does not
    /// start is a journal line of `spawn_as` and nothing on screen (decision for Georg, cleanup-survey.md).
    pub fn open_address(&mut self, addr: &str, w: Where, tile: Option<usize>) {
        let addr = addr.trim();
        if addr.is_empty() {
            return;
        }
        // PK-L1a: a program of the library starts with its own Exec (stick launchers, packages, Terminal).
        if let Some(e) = self.library.by_address(addr).filter(|e| !e.exec.is_empty()) {
            let (exec, a) = (e.argv(), e.address.clone());
            self.open_program(exec, w, tile);
            self.recent_add(&a);
            return;
        }
        let open = resolve(addr);
        // Georg 28.11.: a place moves the file view shown in the tab it would open in; Strg+Enter (a new tile) and
        // another window shown there open a new file view as before.
        let place = match &open {
            Open::Files(Some(at)) => Some(at.as_str()),
            Open::Unknown(a) if crate::room::files_place(a) => Some(a.as_str()),
            _ => None,
        };
        if w == Where::Tab
            && let Some(p) = place
            && self.files_go(p, tile)
        {
            return;
        }
        match open {
            Open::Terminal => {
                self.open_program(crate::terminal::TERMINAL.iter().map(|s| s.to_string()).collect(), w, tile);
            }
            Open::Sofa => {
                self.recent_add(SOFA);
                return self.sofa_switch(crate::sofa::Way::Address);
            }
            Open::Office(_) if !std::path::Path::new(OFFICE_LAUNCHER).is_file() => {
                return self.notice("LibreOffice ist nicht auf dem Stick (\\BITSOS2\\libreoffice\\ und \\BITSOS2\\bin\\libreoffice fehlen)");
            }
            Open::Office(o) => {
                self.open_program(o.argv(), w, tile);
            }
            // WY-5b: bitscomp's own settings page (its prefix comes from the address again).
            Open::Settings(_) => self.open_page(&normalise(addr), w, tile),
            // PK-7a: the "Programme" page, a page window of the same kind.
            Open::Programme(_) => self.open_page(&normalise(addr), w, tile),
            // SYS-A: the program "System", a page window too.
            Open::System(_) => self.open_page(&normalise(addr), w, tile),
            Open::Crash => {
                self.open_program(crate::crash_note::argv(), w, tile);
            }
            // The path keeps its case (Linux names are case-sensitive): it is the recent entry as typed.
            Open::Windows(path) => {
                self.open_program(crate::room::windows_argv(&path), w, tile);
                return self.recent_add(&path);
            }
            Open::Files(at) => return self.files_open(at.as_deref(), w, tile),
            Open::Unknown(a) if crate::room::files_place(&a) => return self.files_open(Some(&a), w, tile),
            Open::Web(a) => self.notice(format!("Webseiten kann BitsOS noch nicht öffnen: {a}")),
            Open::Unknown(a) => self.notice(format!("Unbekannte Adresse: {a}")),
        }
        if !matches!(resolve(addr), Open::Unknown(_) | Open::Web(_)) {
            self.recent_add(&normalise(addr));
        }
    }

    /// The window a new tab opens beside: the one shown in tile `tile`, else the focused one.
    pub(crate) fn shown_in(&self, tile: Option<usize>) -> Option<crate::win::Window> {
        match tile {
            Some(t) => self.ws.tiles.get(t).map(|t| t.stack[t.top].clone()),
            None => self.ws.focused().cloned(),
        }
    }

    /// Starts a program whose first window goes into a new tab of the focused (or given) tile, or a new tile; its
    /// pid, or None when it could not be started (PK-L1b: the library says so).
    pub fn open_program(&mut self, argv: Vec<String>, w: Where, tile: Option<usize>) -> Option<u32> {
        let target = match w {
            Where::Tile => None,
            Where::Tab => self.shown_in(tile),
        };
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        let pid = self.spawn_desktop(&refs);
        if let Some(pid) = pid {
            self.pending_open.push(crate::room_place::PendingOpen { pid, target, room: self.desk.active });
        }
        self.desk.start_forced = false;
        pid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_keys_repeat_enter_and_modifiers_do_not() {
        for k in [Keysym::BackSpace, Keysym::Delete, Keysym::Left, Keysym::Right, Keysym::a, Keysym::adiaeresis] {
            assert!(repeats(k), "{k:?}");
        }
        for k in [Keysym::Return, Keysym::KP_Enter, Keysym::Escape, Keysym::Shift_L, Keysym::Control_L, Keysym::ISO_Level3_Shift] {
            assert!(!repeats(k), "{k:?}");
        }
        assert_eq!(repeat_every(), Duration::from_secs(1) / KEY_REPEAT.rate as u32);
    }

    #[test]
    fn addresses_resolve_to_what_can_be_opened() {
        for a in ["programm/terminal", "terminal", "foot", "App/Terminal", " programm/foot "] {
            assert_eq!(resolve(a), Open::Terminal, "{a}");
        }
        assert_eq!(resolve("einstellungen/aussehen"), Open::Settings("theme".into()));
        assert_eq!(resolve("settings/aussehen/accent"), Open::Settings("theme.accent".into()));
        assert_eq!(resolve("einstellungen/theme.layout"), Open::Settings("theme.layout".into()));
        assert_eq!(resolve("einstellungen"), Open::Settings(String::new()));
        assert_eq!(resolve("einstellungen/aussehen/akzent"), Open::Settings("theme.accent".into()));
        assert_eq!(resolve("Einstellungen/Aufbau/Statusleiste"), Open::Settings("theme.layout.statusbar".into()));
        assert_eq!(resolve("settings/favoriten"), Open::Settings("desktop.favourites".into()));
        // PK-7a: the program page; `apps/` as `app/` is for programm/ (its office words stay apart).
        assert_eq!(resolve("programme/"), Open::Programme(String::new()));
        assert_eq!(resolve("apps"), Open::Programme(String::new()));
        assert_eq!(resolve("Apps/hinzufuegen"), Open::Programme("hinzufuegen".into()));
        assert_eq!(resolve("programme/foot"), Open::Programme("foot".into()));
        assert_eq!(resolve("app/writer"), Open::Office(Office::Writer));
        assert_eq!(resolve("einstellungen/programme"), Open::Settings("pkg".into()));
        for a in ["https://www.elster.de", "youtube.com", "www.example.org", "example.org/a/b"] {
            assert_eq!(resolve(a), Open::Web(a.into()), "{a}");
        }
        assert_eq!(resolve("dokumente/rechnung-oktober"), Open::Unknown("dokumente/rechnung-oktober".into()));
        // Wave 53: a Windows file by its Linux path, its case kept; a bare name stays what it was.
        assert_eq!(resolve(" /data/Downloads/Setup.EXE "), Open::Windows("/data/Downloads/Setup.EXE".into()));
        assert_eq!(resolve("/data/office.msi"), Open::Windows("/data/office.msi".into()));
        assert_eq!(resolve("setup.exe"), Open::Web("setup.exe".into()));
        assert_eq!(resolve("/data/notes.txt"), Open::Unknown("/data/notes.txt".into()));
        assert_eq!(of_window("foot"), "programm/terminal");
        assert_eq!(of_window("Brave-Browser"), "programm/brave-browser");
    }

    #[test]
    fn office_addresses_start_libreoffice_and_name_its_windows() {
        for (a, o) in [("programm/writer", Office::Writer), ("Writer", Office::Writer), ("app/calc", Office::Calc), ("calc", Office::Calc),
            ("programm/impress", Office::Impress), ("draw", Office::Draw), ("libreoffice", Office::Start), ("programm/libreoffice", Office::Start)] {
            assert_eq!(resolve(a), Open::Office(o), "{a}");
        }
        assert_eq!(resolve("programm/writer2"), Open::Unknown("programm/writer2".into()));
        assert_eq!(Office::Writer.argv(), ["/bin/sh", OFFICE_LAUNCHER, "writer"]);
        assert_eq!(Office::Start.argv(), ["/bin/sh", OFFICE_LAUNCHER]);
        for (id, addr) in [("libreoffice-writer", "programm/writer"), ("libreoffice-calc", "programm/calc"), ("libreoffice-impress", "programm/impress"),
            ("libreoffice-draw", "programm/draw"), ("libreoffice-startcenter", "programm/libreoffice"), ("soffice", "programm/libreoffice"),
            ("libreoffice-math", "programm/libreoffice-math"), ("libreoffice-libreoffice", "programm/libreoffice-libreoffice")] {
            assert_eq!(of_window(id), addr, "{id}");
        }
    }

    #[test]
    fn editing_handles_umlauts_and_the_cursor() {
        let mut e = Edit { text: "grüße".into(), cursor: 5, pick: None, tile: None };
        e.backspace();
        assert_eq!(e.text, "grüß");
        e.home();
        e.right();
        e.right();
        e.insert('X');
        assert_eq!(e.text, "grXüß");
        assert_eq!(e.before(), "grX");
        e.delete();
        assert_eq!(e.text, "grXß");
        e.end();
        e.insert('€');
        assert_eq!(e.text, "grXß€");
    }
}

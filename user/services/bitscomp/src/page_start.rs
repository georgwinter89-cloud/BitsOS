//! How a page window starts (from page_app, which grew too long): the program bitscomp runs for it (itself, with
//! `page` and the address), how bitscomp knows that program again among those it started, and the page's state
//! made when it started.

use crate::address::Where;
use crate::page_app::PageState;
use crate::page_kind::PageKind;
use crate::state::App;

/// The program that shows a page: this bitscomp (its path, so a restored session finds it again).
pub fn argv(address: &str) -> Vec<String> {
    // Without /proc/self/exe the name alone, found through PATH as at the first start.
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "bitscomp".into());
    vec![exe, "page".into(), address.into()]
}

pub(crate) fn is_page_argv(argv: &[&str]) -> Option<String> {
    let name = std::path::Path::new(argv.first()?).file_name()?.to_str()?;
    (name == "bitscomp" && argv.get(1) == Some(&"page")).then(|| argv.get(2).copied().unwrap_or("einstellungen").to_string())
}

impl App {
    /// Opens the settings page for `address` (`einstellungen/...`) like a program: a tab or a tile.
    pub fn open_page(&mut self, address: &str, w: Where, tile: Option<usize>) {
        let kind = match PageKind::of_address(address) {
            PageKind::Programme => "programme",
            PageKind::Ki => "ki",
            PageKind::WerHatWas => "werhatwas",
            PageKind::Update => "aktualisieren",
            PageKind::TvBlock => "fernseher-sperre",
            PageKind::System => "system",
            PageKind::Settings => "settings",
            PageKind::Files => "files",
            // FP-1: a program window opens for its program's line only (pwin/link.rs), never by an address.
            PageKind::Program => return self.notice("Ein Programmfenster öffnet nur sein Programm."),
        };
        eprintln!("bitscomp: {kind} page {address}");
        self.open_program(argv(address), w, tile);
    }

    /// Called for every program bitscomp starts: a page gets its state.
    pub fn page_spawned(&mut self, pid: u32, argv: &[&str]) {
        if let Some(a) = is_page_argv(argv) {
            let mut s = PageState::new(&a);
            let kind = s.kind;
            if kind == PageKind::Program {
                let Some((of, _)) = crate::pwin::page::of_argv(argv.get(3..).unwrap_or(&[])) else {
                    return eprintln!("bitscomp: page {pid}: a program window without its id, app id and title");
                };
                s.address = format!("programm/{}", of.app_id);
                s.prog = Some(of);
            }
            self.pages.by_pid.insert(pid, s);
            self.page_tab_resolve(pid);
            self.page_view_refresh(pid);
            match kind {
                PageKind::Programme => self.prog_opened(pid, &a),
                PageKind::Ki => {
                    self.ki_helpers_scan();
                    self.ki_refresh();
                }
                PageKind::WerHatWas => {
                    self.wer.only = crate::sys_wer::program_of(&a);
                    self.wer_opened();
                }
                PageKind::System => self.sys_opened(),
                PageKind::Update => self.upd_opened(),
                PageKind::TvBlock => self.tvp_opened(),
                PageKind::Program => self.pwin_spawned(pid),
                // Wave 60: the file view's process connects on its own (files_page).
                PageKind::Settings | PageKind::Files => {}
            }
        }
    }
}

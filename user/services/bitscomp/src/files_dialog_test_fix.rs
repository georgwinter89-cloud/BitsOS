//! Wave 62: what the file dialog's host tests share: a program's request, and the dialog's view in either look
//! at the draft's window size, begun in the draft's Bilder folder and listed as the engine would list it.

use std::path::PathBuf;

use crate::files_dialog::{Dialog, Filter, GLOB, Method, Opts, Request};
use crate::files_model::{Cmd, View};
use crate::room::RoomKind;

/// The Windows look's Bilder folder (D:\Bilder) and the BitsOS look's.
pub const WIN_BILDER: &str = "/data/Bilder";
pub fn bits_bilder() -> String {
    format!("{}/Bilder", crate::files_bits_test_fix::HOME)
}

pub fn glob(name: &str, patterns: &[&str]) -> Filter {
    Filter { name: name.into(), rules: patterns.iter().map(|p| (GLOB, p.to_string())).collect() }
}

/// A request of `method` with nothing set but its folder (none: "").
pub fn req(method: Method, folder: &str) -> Request {
    let opts = Opts {
        accept_label: None,
        modal: true,
        multiple: false,
        directory: false,
        filters: Vec::new(),
        current_filter: None,
        choices: Vec::new(),
        current_name: None,
        current_folder: (!folder.is_empty()).then(|| PathBuf::from(folder)),
        current_file: None,
        files: Vec::new(),
    };
    Request { id: 7, method, title: "Datei öffnen".into(), opts, program: "org.example.Brief".into() }
}

/// The dialog of `r` in `look`'s view, its folder listed (the draft's pictures); the commands its start gave.
pub fn dialog(look: RoomKind, r: Request) -> (View, Vec<Cmd>) {
    let (mut v, entries) = match look {
        RoomKind::Windows => (crate::files_test_fix::view(), crate::files_test_fix::bilder()),
        RoomKind::BitsOs => (crate::files_bits_test_fix::bare(), crate::files_bits_test_fix::bilder()),
    };
    let win = v.size;
    let mut d = Dialog::new(r, look);
    d.win = win;
    let cmds = v.dialog_start(d, None);
    v.size = crate::files_proc::dialog::view_size(&v, win);
    let dir = v.folder().map(PathBuf::from).expect("a folder");
    match look {
        RoomKind::Windows => {
            let seq = v.seq;
            v.listed(seq, Ok(bitsfiles::Listing { dir, entries, hidden: 0, unreadable: Vec::new() }));
        }
        // The BitsOS look's listing comes with its facts (the rights, the counts).
        RoomKind::BitsOs => crate::files_bits_test_fix::list(&mut v, &dir.display().to_string(), entries),
    }
    (v, cmds)
}

/// What the view's commands are after the dialog's gate (as the process runs them).
pub fn gated(v: &mut View, cmds: Vec<Cmd>) -> Vec<Cmd> {
    let mut out = Vec::new();
    for c in cmds {
        match v.gate(c) {
            Ok(c) => out.push(c),
            Err(more) => out.extend(gated(v, more)),
        }
    }
    out
}

/// The answer a list of commands sends, if any.
pub fn sent(cmds: &[Cmd]) -> Option<crate::files_dialog::Answer> {
    cmds.iter().find_map(|c| match c {
        Cmd::Dialog(crate::files_dialog::DialogCmd::Send(a)) => Some(a.clone()),
        _ => None,
    })
}

/// What a list of commands chooses, if it sends a choice.
pub fn picked(cmds: &[Cmd]) -> Option<crate::files_dialog::Chosen> {
    sent(cmds).and_then(|a| a.chosen)
}

/// A path as the answer carries it.
pub fn path(p: &str) -> PathBuf {
    PathBuf::from(p)
}

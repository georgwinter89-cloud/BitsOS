//! Who may open a program window, decided before a byte of the line is read: the peer runs as the session's uid,
//! was not started by MCP's `run` (A5), and the kernel's record of its program (SO_PEERSEC, usys::label, as
//! portal_link and assist_peer read it) names the program of a `.desktop` file with `X-BitsOS-Window`
//! (entry.rs: a stick program by its path, a package's by its file and the package's program id). A kernel that
//! keeps no record (a Linux host) leaves nobody to tell apart, and is refused: no name or pid stands in for it.

use crate::library::Index;

/// A window the judged program may open: its id, the library entry's id (the window's app id, so the launcher
/// knows it as the program's), its name (the window's title, never the program's own words), and whether the entry
/// names a service (`X-BitsOS-Serve`), which may open the line without the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed {
    pub window: String,
    pub entry: String,
    pub name: String,
    pub serve: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Judged {
    pub pid: u32,
    /// The program in the log's words.
    pub exe: String,
    pub windows: Vec<Allowed>,
}

/// The verdict on a peer: `cred` its SO_PEERCRED (pid, uid), `own` the session's uid, `label` its SO_PEERSEC, `at`
/// the file system's (device, inode) of a path (`usys::label::on_disk`), `ix` the library's index.
pub fn judge(cred: Option<(i32, u32)>, own: u32, label: Option<&[u8]>, at: impl FnOnce(&str) -> Option<(u64, u64)>, ix: &Index) -> Result<Judged, String> {
    let (pid, f) = crate::clients::recorded_peer(cred, own, label)?;
    if f.program == usys::label::MCP_PROGRAM {
        return Err(format!("pid {pid} was started by MCP's run, which opens no program window"));
    }
    let told = f.runs().and_then(|r| r.told(at));
    let found = crate::pwin::entry::of_program(ix, told.as_deref(), &f);
    let Some(exe) = found.first().map(|(_, w)| w.program.shown().to_string()) else {
        let place = if f.path.is_empty() { "a view of its own" } else { f.path };
        let what = told.unwrap_or_else(|| format!("the file {}:{} of program {} ({place})", f.dev, f.ino, f.program));
        return Err(format!("pid {pid} is {what}, which no .desktop file with {} names", desktopentry::WINDOW_KEY));
    };
    let windows = found.into_iter().map(|(e, w)| Allowed { window: w.id.clone(), entry: e.id.clone(), name: e.name.clone(), serve: !w.serve.is_empty() }).collect();
    Ok(Judged { pid, exe, windows })
}

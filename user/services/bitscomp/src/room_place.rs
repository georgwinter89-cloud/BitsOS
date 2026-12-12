//! A program's first window goes into the workspace it was started from (wave 53: an `.exe` opens in the room it
//! was started in), also when another one is shown by the time the window comes (Wine's first start is slow).
//! `place_new` (place.rs) finds the start; this file puts the window there.

use crate::layout::Workspace;
use crate::state::App;
use crate::win::Window;

/// A program opened from the address bar, the start page, the library or a key: its pid, the window whose stack
/// gets the new tab (`None`: a new tile) and the workspace it was started from.
pub struct PendingOpen {
    pub pid: u32,
    pub target: Option<Window>,
    pub room: usize,
}

/// Workspace index `room` after workspace `gone` was taken out and its windows went to `to` (indices as before).
pub fn shifted(room: usize, gone: usize, to: usize) -> usize {
    let at = if room == gone { to } else { room };
    if at > gone { at - 1 } else { at }
}

/// Adds `w` to `ws` as a started program's first window: a new tile (focused there), or a tab on `target`'s stack.
fn add_started(ws: &mut Workspace<Window>, w: &Window, target: Option<&Window>, shown: bool) {
    if shown {
        ws.add(w.clone());
    } else {
        ws.add_behind(w.clone());
    }
    if let Some(t) = target {
        crate::place::stack_onto(ws, w, t);
    }
    ws.focus_window(w);
}

impl App {
    /// The first window of start `p`: into its workspace, unmapped when that one is not shown.
    pub fn place_pending(&mut self, w: &Window, p: &PendingOpen) {
        // A room index past the list (none should be: `room_take` shifts them) counts as the shown one, as for a restore.
        let shown = p.room == self.desk.active || p.room >= self.ws_count();
        let ws = if shown { &mut self.ws } else { &mut self.desk.parked[p.room] };
        add_started(ws, w, p.target.as_ref(), shown);
        if shown {
            return;
        }
        self.space.unmap_elem(w);
        eprintln!("bitscomp: a window of pid {} opened in workspace {} (started there, another one is shown)", p.pid, p.room + 1);
        self.chrome_dirty();
    }
}

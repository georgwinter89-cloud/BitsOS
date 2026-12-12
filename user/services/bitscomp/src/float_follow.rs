//! Wave 63: a floating frame takes the size its client chose itself. xdg-shell lets a client keep its own size
//! against a configure without states, and Wine does; bitscomp's frame then follows the window geometry the client
//! committed (as sway and KWin do), instead of framing a buffer of another size (Georg 28.11.).

use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::xdg::XdgToplevelSurfaceData;

use crate::layout::{Place, Rect};
use crate::state::App;
use crate::win::Window;

impl App {
    /// After a commit of `window`: a floating, not maximised xdg window that showed a frame and answered every
    /// configure sent to it gets a frame around the geometry it committed (cut to the work area). Its client acked
    /// bitscomp's last size before, so a size it keeps is its own choice, not one on the way.
    pub(crate) fn float_follow(&mut self, window: &Window) {
        let Some(toplevel) = window.toplevel() else { return };
        let floats = matches!(self.ws.find(window), Some(Place::Floating { .. })) && !self.ws.is_fullscreen(window);
        if !floats || !crate::handlers::has_drawn(window) {
            return;
        }
        let answered = with_states(toplevel.wl_surface(), |s| {
            let d = s.data_map.get::<XdgToplevelSurfaceData>().expect("a toplevel's surface has its xdg data").lock();
            d.expect("smithay's toplevel lock is never poisoned").pending_configures().is_empty()
        });
        let g = window.geometry().size;
        if !answered || g.w <= 0 || g.h <= 0 {
            return;
        }
        let f = self.frame_around(Rect { x: 0, y: 0, w: g.w, h: g.h });
        if self.ws.follow_float(window, (f.w, f.h), self.area()) {
            self.layout_dirty = true;
        }
    }
}

#[cfg(test)]
#[path = "float_follow_tests.rs"]
mod float_follow_tests;

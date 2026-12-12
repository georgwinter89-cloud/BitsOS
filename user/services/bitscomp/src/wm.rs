//! Window management: turns the workspace layout into configures, the space and the keyboard focus.

use smithay::desktop::WindowSurfaceType;
use crate::win::Window;
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::utils::{Logical, Point, SERIAL_COUNTER};

use crate::grab::Grab;
use crate::layout::{Place, Placement, Rect};
use crate::state::App;
use crate::zones::{self, Part};

/// What lies under the pointer.
pub enum Hit {
    Surface(WlSurface, Point<f64, Logical>),
    /// bitscomp's own frame of a window: header, its buttons and tabs, borders, a floating window's edges.
    Deco(Window, Place, Part),
    /// The gap between tile `i` and `i + 1`.
    Gap(usize),
    /// bitscomp's chrome, start page, suggestions (WY-5).
    Spot(crate::desk::Spot),
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    None,
    Float,
    Stack,
    Unstack,
    Flip(i32),
    Focus(i32),
    Grow(f32),
    Close,
    /// End the window's program (SIGTERM, SIGKILL after 2 s: `ending`), whether it answers or not.
    Kill,
    Terminal,
    /// STB: a terminal whose shell is root's after sudo's password (`sudo -i`).
    RootTerminal,
    Quit,
    /// WY-5: workspaces, the address bar, Claude's sidebar.
    NewWorkspace,
    /// Wave 53: "Neuer Windows-Raum" (plan/spec/windows-raeume.md).
    NewWindowsRoom,
    RemoveWorkspace,
    Workspace(usize),
    Address,
    /// Claude's sidebar docked or folded away (a revealed one is docked: pinned).
    Sidebar,
    /// WY-5c: the workspace list docked or folded away, as `Sidebar`.
    Workspaces,
    /// WY-5c: maximise the focused window to the whole screen, and back (a tiled one floats first).
    Maximise,
    /// WY-12: minimise the focused window (Super+Down, `ctl minimize`).
    Minimize,
    /// C (12.11.): the newest minimised window of the shown workspace comes back (Super+Shift+Up).
    Unminimize,
    /// WY-12: Alt+Tab (1) and Shift+Alt+Tab (-1): the next window; a minimised one is restored.
    Switch(i32),
    /// PK-L1b: the circle menu of a library tile: pin to (or loosen from) the start page, start in a new tile.
    LibraryPin,
    LibraryTile,
    /// PK-7a: "Programm verwalten" and "Entfernen" of a package tile: the "Programme" page.
    LibraryManage,
    LibraryRemove,
    /// GM-6a: Win+Esc: into the sofa mode or out of it.
    Sofa,
    /// FELD: Win+Space: the Feld opens or closes.
    Feld,
    /// REWIND: Win+Tab (1) and Shift+Win+Tab (-1): the next or the previous workspace, wrapping around.
    CycleWorkspace(i32),
    /// REWIND: Win+Z: the rewind view opens or closes (grey: says why).
    Rewind,
}

impl App {
    /// Where the tiles go: inside the chrome (WY-5); `tile_frames` keeps the gap at its edges.
    pub fn area(&self) -> Rect {
        self.chrome().work
    }

    /// The client's part of a frame; the rest is the server-side header and border.
    pub fn content_rect(&self, frame: Rect) -> Rect {
        let t = &self.theme;
        Rect {
            x: frame.x + t.border,
            y: frame.y + t.header_height,
            w: (frame.w - 2 * t.border).max(1),
            h: (frame.h - t.header_height - t.border).max(1),
        }
    }

    /// The frame around a client part (`content_rect`'s inverse): the header above it, the border around.
    pub fn frame_around(&self, c: Rect) -> Rect {
        let t = &self.theme;
        Rect { x: c.x - t.border, y: c.y - t.header_height, w: c.w + 2 * t.border, h: c.h + t.header_height + t.border }
    }

    /// Where the window's buffer origin goes (its geometry may start inside the buffer, e.g. shadows).
    pub fn window_origin(&self, w: &Window, frame: Rect) -> Point<i32, Logical> {
        let c = self.content_rect(frame);
        Point::from((c.x, c.y)) - w.geometry().loc
    }

    pub fn placements(&self) -> Vec<Placement<Window>> {
        self.fit(self.ws.arrange(self.area(), self.area_full(), self.theme.gap))
    }

    /// The placements as drawn and hit: while "Startseite" puts the start page over the workspace's windows (B,
    /// 12.11.) none is shown or takes the pointer; they keep their places (layout and configure use `placements`)
    /// and come back unchanged.
    pub fn drawn_placements(&self) -> Vec<Placement<Window>> {
        let mut v = self.placements();
        if self.desk.start_forced {
            v.iter_mut().for_each(|p| p.visible = false);
        }
        v
    }

    /// WY-8: a fullscreen window's frame is grown by the header and border, so that its client part
    /// (`content_rect`, which every drawing and hit test uses) is exactly the screen; the frame itself lies
    /// outside the screen and is not drawn (`paint::order`).
    pub fn fit(&self, mut v: Vec<Placement<Window>>) -> Vec<Placement<Window>> {
        for p in v.iter_mut().filter(|p| p.fullscreen) {
            p.frame = self.frame_around(p.frame);
        }
        v
    }

    /// Size and states of one placed window as pending state, sent unless the client is hung or has not had its
    /// first configure yet (then that one carries them); returns whether a configure went out.
    pub fn configure(&self, p: &Placement<Window>) -> bool {
        let c = self.content_rect(p.frame);
        // WY-3: an X11 window gets its place through the WM (a ConfigureWindow at the next turn).
        let Some(toplevel) = p.win.toplevel() else {
            if let Some(x) = p.win.x11() {
                x.want_geo.set(Some(smithay::utils::Rectangle::new((c.x, c.y).into(), (c.w, c.h).into())));
                x.activated.set(p.focused);
            }
            return false;
        };
        toplevel.with_pending_state(|s| s.size = Some((c.w, c.h).into()));
        // A maximised window is `maximized` and tiled on all sides for the client: no shadows, square corners.
        let tiled = p.maximised || p.fullscreen || matches!(p.place, Place::Tiled { .. });
        App::tiled_states(toplevel, tiled, p.maximised, p.focused, p.fullscreen);
        // Wave 63: while its edge is dragged a window is `resizing`, so a client that keeps its own size against a
        // configure without states (Wine) takes the dragged one (`float_follow`).
        let resizing = matches!(&self.grab, Some(Grab::Resize { window, .. }) if *window == p.win);
        toplevel.with_pending_state(|s| {
            if resizing {
                s.states.set(xdg_toplevel::State::Resizing);
            } else {
                s.states.unset(xdg_toplevel::State::Resizing);
            }
        });
        // B4: a hung client gets no configures (they would only pile up in its socket); the pending state
        // goes out when it answers again (`answer` marks the layout dirty).
        toplevel.is_initial_configure_sent() && !self.is_hung(&p.win) && toplevel.send_pending_configure().is_some()
    }

    pub fn apply_layout(&mut self) {
        self.layout_dirty = false;
        self.needs_frame = true;
        // WY-5c: maximised floats follow the screen, the others keep their header on it (a scale change moves the
        // edges under them).
        let (full, header) = (self.area_full(), self.theme.header_height);
        self.ws.fit_floats(full, header);
        if let Some(w) = self.ws.settle_fullscreen() {
            eprintln!("bitscomp: window {} leaves fullscreen (the focus moved on)", crate::ctl::win_id(&w));
        }
        for p in self.placements() {
            self.configure(&p);
            if p.visible {
                let origin = self.window_origin(&p.win, p.frame) + p.win.geometry().loc;
                self.space.map_element(p.win.clone(), origin, false);
            } else {
                self.space.unmap_elem(&p.win);
            }
        }
        self.sync_keyboard_focus();
    }

    /// The keys go to the window the layout focuses once it showed its first frame (`has_drawn`), as GNOME and
    /// Sway focus a window at its map: Wine 11 makes a window the foreground one only when wl_keyboard.enter finds
    /// it set up, which it is only after its initial commit. Until then the keys stay where they were, unless that
    /// window is hidden or gone now (no key goes to a window that is not shown).
    pub fn sync_keyboard_focus(&mut self) {
        // Wave 62: a window with a file dialog open gives the focus to the dialog.
        self.modal_focus();
        let kb = self.seat.get_keyboard().unwrap();
        // A hung client gets no keys: they would only wait in its socket and arrive all at once later.
        let focus = match self.ws.focused().filter(|w| !self.is_hung(w)) {
            Some(w) if crate::handlers::has_drawn(w) => w.surface(),
            Some(_) => {
                let shown = self.placements();
                let usable = |p: &Placement<Window>| p.visible && !self.is_hung(&p.win);
                kb.current_focus().filter(|s| shown.iter().any(|p| usable(p) && p.win.surface().as_ref() == Some(s)))
            }
            None => None,
        };
        if kb.current_focus() != focus {
            // CL-3b: a window that takes the focus takes the keys from the assistant's input line too.
            if focus.is_some() {
                self.assist_blur();
            }
            kb.set_focus(self, focus, SERIAL_COUNTER.next_serial());
        }
    }

    pub fn forget_window(&mut self, w: &Window) {
        self.anim_closed(w, false);
        self.dialog_parent_gone(w);
        self.start_window_gone(w);
        self.habit_closed(w);
        self.lock.changed();
        self.ws.remove(w);
        self.forget_parked(w);
        self.anchors.retain(|_, a| a != w);
        self.pending_open.iter_mut().for_each(|p| {
            if p.target.as_ref() == Some(w) {
                p.target = None;
            }
        });
        self.space.unmap_elem(w);
        if let Some(id) = w.surface().map(|s| s.id()) {
            self.deco.retain(|(k, _), _| *k != id);
            self.corner_img.retain(|(k, _), _| *k != id);
            self.veil.remove(&id);
        }
        self.deco_img.retain(|k, _| w.surface().is_none_or(|s| *k != s.id()));
        if self.grab.as_ref().is_some_and(|g| g.window() == Some(w)) {
            self.grab = None;
        }
        if self.menu.as_ref().is_some_and(|m| m.target.as_ref() == Some(w)) {
            self.menu = None;
        }
        if self.hover.as_ref().is_some_and(|(h, _)| h == w) {
            self.hover = None;
        }
        if self.last_click.as_ref().is_some_and(|(h, _, _)| h == w) {
            self.last_click = None;
        }
        self.layout_dirty = true;
        self.session_dirty();
        self.play_gone(w);
        self.sofa_window_gone();
    }

    /// What lies under `pos`; a window with a file dialog open over it is the dialog's to raise (wave 62).
    pub fn hit(&self, pos: Point<f64, Logical>) -> Hit {
        self.modal_hit(self.hit_any(pos))
    }

    /// The suggestions first, then floating windows (WY-5c: above every bar), then the chrome and the start page,
    /// the gaps, the tiles.
    fn hit_any(&self, pos: Point<f64, Logical>) -> Hit {
        // A (12.11.): the question about closing a workspace is modal: it takes every click.
        if let Some(s) = self.ws_ask_spot(pos.x, pos.y) {
            return Hit::Spot(s);
        }
        // C (12.11.): the open list of minimised windows lies over the windows.
        if let Some(s) = self.min_list_spot(pos.x, pos.y) {
            return Hit::Spot(s);
        }
        // Wave 70 (TB): the TV item's open list lies over the windows too.
        if let Some(s) = self.tv_list_spot(pos.x, pos.y) {
            return Hit::Spot(s);
        }
        if let Some(i) = self.suggest_at(pos.x, pos.y) {
            return Hit::Spot(crate::desk::Spot::Suggest(i));
        }
        // A program's notification lies over the windows, as the notice line is drawn; a click takes it there.
        if let Some(s) = self.notice_spot(pos.x, pos.y) {
            return Hit::Spot(s);
        }
        // WY-3: an X11 menu or tooltip lies over everything, where its program put it.
        for w in self.x_unmanaged().iter().rev() {
            let at = w.x11().expect(crate::xwayland::UNMANAGED_IS_X11).geo.get().loc;
            if let Some((s, loc)) = w.surface_under(pos - at.to_f64(), WindowSurfaceType::ALL) {
                return Hit::Surface(s, (loc + at).to_f64());
            }
        }
        let placements: Vec<_> = self.drawn_placements().into_iter().rev().filter(|p| p.visible).collect();
        if let Some(p) = placements.iter().find(|p| p.fullscreen) {
            // WY-8: the whole screen is the client's: no bars, no frame, no resize edges (a hung one keeps the
            // veil's buttons).
            return match self.hit_window(p, pos) {
                Some(h @ (Hit::Surface(..) | Hit::Deco(_, _, Part::Kill | Part::Wait))) => h,
                _ => Hit::Nothing,
            };
        }
        let (floats, tiles): (Vec<_>, Vec<_>) =
            placements.into_iter().partition(|p| matches!(p.place, Place::Floating { .. }));
        for p in floats {
            if !p.maximised && let Some(e) = zones::resize_edges(p.frame, &self.theme, pos.x, pos.y) {
                return Hit::Deco(p.win, p.place, Part::Resize(e));
            }
            if let Some(h) = self.hit_window(&p, pos) {
                return h;
            }
        }
        if let Some(s) = self.spot_at(pos.x, pos.y) {
            return Hit::Spot(s);
        }
        if self.chrome().covers(pos.x, pos.y) {
            return Hit::Nothing;
        }
        let frames = self.ws.tile_frames(self.area(), self.theme.gap);
        if let Some(i) = zones::gap_at(&frames, &self.theme, pos.x, pos.y) {
            return Hit::Gap(i);
        }
        tiles.iter().find_map(|p| self.hit_window(p, pos)).unwrap_or(Hit::Nothing)
    }

    /// Whether a floating window lies under (x, y) (its frame or its resize margin).
    pub fn float_at(&self, x: f64, y: f64) -> bool {
        let m = self.theme.resize_margin;
        self.ws.floating.iter().any(|f| Rect { x: f.rect.x - m, y: f.rect.y - m, w: f.rect.w + 2 * m, h: f.rect.h + 2 * m }.contains(x, y))
    }

    fn hit_window(&self, p: &Placement<Window>, pos: Point<f64, Logical>) -> Option<Hit> {
        if self.is_hung(&p.win) {
            // The veil is bitscomp's: its button ends the program, the rest of it is like the frame's body.
            let body = self.content_rect(p.frame);
            if crate::veil::shown(self, &p.win) {
                if crate::veil::kill_button(body, &self.theme).contains(pos.x, pos.y) {
                    return Some(Hit::Deco(p.win.clone(), p.place, Part::Kill));
                }
                if crate::veil::wait_button(body, &self.theme).contains(pos.x, pos.y) {
                    return Some(Hit::Deco(p.win.clone(), p.place, Part::Wait));
                }
            }
            return p.frame.contains(pos.x, pos.y).then(|| {
                Hit::Deco(p.win.clone(), p.place, zones::header_part(p.frame, p.place, &self.theme, pos.x, pos.y))
            });
        }
        if let Some(s) = self.page_hit(&p.win, p.frame, pos.x, pos.y) {
            return Some(Hit::Spot(s));
        }
        let origin = self.window_origin(&p.win, p.frame);
        // Wave 63: what a client's buffer has past its frame is not drawn (`render_clipped`), so it takes no
        // pointer either; its popups may hang out of the frame.
        let kinds = if self.content_rect(p.frame).contains(pos.x, pos.y) { WindowSurfaceType::ALL } else { WindowSurfaceType::POPUP };
        if let Some((s, loc)) = p.win.surface_under(pos - origin.to_f64(), kinds) {
            return Some(Hit::Surface(s, (loc + origin).to_f64()));
        }
        p.frame
            .contains(pos.x, pos.y)
            .then(|| Hit::Deco(p.win.clone(), p.place, zones::header_part(p.frame, p.place, &self.theme, pos.x, pos.y)))
    }

    /// A client's own "move" request (e.g. a drag on Brave's tab strip) floats the window and moves it.
    pub fn begin_move(&mut self, w: &Window) {
        if matches!(self.ws.find(w), Some(Place::Tiled { .. })) {
            self.ws.toggle_float(w, self.area());
        }
        self.ws.focus_window(w);
        if let Some(Place::Floating { index }) = self.ws.find(w) {
            // A maximised window gets its old size back under the pointer, as a header drag does.
            self.unmax_at(index, self.pointer.x, self.pointer.y);
            let r = self.ws.floating[index].rect;
            let grab = self.pointer - Point::from((r.x as f64, r.y as f64));
            self.grab = Some(Grab::MoveFloat { window: w.clone(), grab });
        }
        self.layout_dirty = true;
    }

    /// Runs an action on a given window (the circle menu, a header button) instead of the focused one.
    pub fn act_on(&mut self, target: Option<&Window>, action: Action) {
        if let Some(w) = target {
            if self.ws.find(w).is_none() {
                return;
            }
            self.ws.focus_window(w);
        }
        self.act(action);
    }

    /// One arm per `Action`, the desktop's table of what a shortcut, a button or `ctl` does.
    pub fn act(&mut self, action: Action) {
        // GM-6a: a workspace key in the sofa mode shows the desktop first (then the key does what it does there).
        if self.sofa.active && matches!(action, Action::NewWorkspace | Action::NewWindowsRoom | Action::RemoveWorkspace | Action::Workspace(_)) {
            self.sofa_switch(crate::sofa::Way::Workspace);
        }
        let focused = self.ws.focused().cloned();
        match action {
            Action::None => return,
            Action::Sofa => {
                self.rewind_close("Win+Esc");
                return self.sofa_switch(crate::sofa::Way::WinEsc);
            }
            Action::Rewind => return self.rewind_button("Win+Z"),
            Action::Feld => return self.feld_toggle("Win+Space"),
            Action::CycleWorkspace(dir) => return self.ws_cycle(dir),
            Action::Float => {
                if let Some(w) = focused {
                    self.ws.toggle_float(&w, self.area());
                }
            }
            Action::Stack => {
                self.ws.stack_focused();
            }
            Action::Unstack => {
                self.ws.unstack_focused();
            }
            Action::Flip(dir) => {
                if let crate::layout::Focus::Tile(t) = self.ws.focus {
                    self.ws.flip(t, dir);
                }
            }
            Action::Focus(dir) => self.ws.focus_step(dir),
            Action::Minimize => {
                if let Some(w) = focused {
                    self.minimize(&w, "keys");
                }
            }
            Action::Unminimize => {
                if let Some(w) = self.ws.minimized.last().map(|m| m.win.clone()) {
                    self.unminimize(&w, "keys");
                }
            }
            Action::Switch(dir) => self.switch_window(dir),
            Action::LibraryPin => self.library_pin(),
            Action::LibraryTile => self.library_new_tile(),
            Action::LibraryManage => self.library_manage(false),
            Action::LibraryRemove => self.library_manage(true),
            Action::Grow(d) => {
                self.ws.grow_focused(d);
            }
            Action::Close => {
                if let Some(w) = focused.as_ref() {
                    crate::xwm::close(w);
                }
            }
            Action::Kill => {
                if let Some(w) = focused {
                    self.end_window_said(&w, "Programm beenden");
                }
            }
            Action::Terminal => {
                self.open_program(crate::terminal::TERMINAL.iter().map(|s| s.to_string()).collect(), crate::address::Where::Tile, None);
            }
            Action::RootTerminal => {
                self.open_program(crate::terminal::root_terminal(), crate::address::Where::Tile, None);
            }
            Action::Quit => self.quit = true,
            Action::NewWorkspace => {
                self.ws_new();
            }
            Action::NewWindowsRoom => {
                self.ws_new_kind(crate::room::RoomKind::Windows);
            }
            Action::RemoveWorkspace => {
                self.ws_remove(self.desk.active);
            }
            Action::Workspace(i) => {
                if self.ws_switch(i) {
                    // AS-1: the set's switch (absicht: Wechsel.dc.html's circle wipe).
                    self.anim_switch();
                }
            }
            Action::Address => {
                let tile = match (self.theme.layout.address_top, self.ws.focus) {
                    (false, crate::layout::Focus::Tile(t)) => Some(t),
                    _ => None,
                };
                self.address_begin(tile);
            }
            Action::Sidebar => {
                let docked = self.theme.layout.sidebar;
                self.set_bar(crate::desk::SIDEBAR_KEY, !docked);
            }
            Action::Workspaces => {
                let docked = self.theme.layout.workspaces;
                self.set_bar(crate::desk::WORKSPACES_KEY, !docked);
            }
            Action::Maximise => {
                // WY-8: on a fullscreen window the desktop's own maximise is the way out of it (Esc and F11 are
                // the client's); it does not maximise as well.
                if let Some(w) = focused.as_ref().filter(|w| self.ws.is_fullscreen(w)) {
                    self.ws.set_fullscreen(w, false);
                    eprintln!("bitscomp: window {} leaves fullscreen (Maximise)", crate::ctl::win_id(w));
                } else if let Some(w) = focused {
                    if matches!(self.ws.find(&w), Some(Place::Tiled { .. })) {
                        self.ws.toggle_float(&w, self.area());
                    }
                    self.ws.toggle_max(&w, self.area_full());
                    eprintln!("bitscomp: window {} {}", crate::ctl::win_id(&w), if self.ws.is_max(&w) { "maximised" } else { "restored" });
                }
            }
        }
        self.layout_dirty = true;
    }

    /// "Beenden" from a button, a key or the task manager: nobody reads `end_window`'s answer there, so what it could
    /// not do (its one error: a window whose client left already) is said.
    pub fn end_window_said(&mut self, w: &Window, why: &str) {
        if let Err(e) = self.end_window(w, why) {
            crate::report::error("window.end_refused", e);
        }
    }

    /// A start that keeps bitscomp's stderr for its output (`ctl spawn`).
    pub fn spawn(&mut self, argv: &[&str]) -> Option<u32> {
        self.spawn_as(argv, false)
    }

    /// PE-1: a start from the desktop: its output goes into a pipe of its own and an early or failed end shows a
    /// notice (`prog_note`).
    pub fn spawn_desktop(&mut self, argv: &[&str]) -> Option<u32> {
        self.spawn_as(argv, true)
    }

    fn spawn_as(&mut self, argv: &[&str], desktop: bool) -> Option<u32> {
        let (cmd, args) = argv.split_first()?;
        // The child's PATH (spawn_env wins over ours): the trampoline's execvp searches that one.
        let path = crate::spawn::child_path(&self.spawn_env, crate::report::env("PATH"));
        if !crate::spawn::found(cmd, &path, crate::spawn::executable) {
            eprintln!("bitscomp: cannot start {cmd}: not found (PATH={path})");
            return None;
        }
        let parent = std::process::id() as libc::pid_t;
        // WY-7: through the trampoline (posix_spawn, no fork of the compositor: `spawn`), else forked as before.
        let mut c = match crate::spawn::trampoline() {
            Some(t) => {
                let mut c = std::process::Command::new(t);
                c.arg("exec").arg(parent.to_string()).arg(cmd);
                c
            }
            None => {
                let mut c = std::process::Command::new(cmd);
                crate::spawn::ends_with_us(&mut c);
                c
            }
        };
        // WY-5b: foot gets the theme's colours; only the exec sees it (the session keeps `argv`).
        let foot = crate::foot::is_foot(cmd);
        let foot_file = foot && self.foot_config_arg().map(|a| c.arg(a)).is_some();
        if foot {
            // GPY: the symbol fonts as foot's fallbacks; only the exec sees them (the session keeps `argv`).
            c.args(args.iter().map(|a| crate::terminal::with_symbols(a).unwrap_or_else(|| a.to_string())));
        } else {
            c.args(args);
        }
        child_env(&mut c, &self.socket_name, crate::xwayland::display(self).as_deref(), &self.spawn_env);
        // Never bitscomp's own stdin (a root start's console terminal: not the user's to read or write).
        c.stdin(std::process::Stdio::null());
        // Own process group (pgid = its pid): the SIGTERM/SIGKILL at bitscomp's end goes to the group and so also
        // reaches helpers it started in the same group.
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        // PE-1: a page is bitscomp's own window; its lines stay in the journal as before.
        let pipe = match (desktop && crate::page_app::is_page_argv(argv).is_none()).then(|| self.prog_pipe()).flatten() {
            Some((p, w)) => match w.try_clone() {
                Ok(e) => {
                    c.stdout(std::process::Stdio::from(w)).stderr(std::process::Stdio::from(e));
                    Some(p)
                }
                // No fd left for the second end: the program starts without its lines in the journal.
                Err(e) => {
                    crate::report::error("spawn.journal_unpiped", e);
                    self.prog_unused(p);
                    None
                }
            },
            None => None,
        };
        let spawned = c.spawn();
        // The write ends belong to the child now: ours close here, so the pipe ends when the program's do.
        drop(c);
        match spawned {
            Ok(child) => {
                let pid = child.id();
                self.children.push((child, std::time::Instant::now()));
                // WY-7: the start is answered on the screen at the next frame (the "starting" mark).
                self.launches.started(pid, crate::pacer::now());
                self.needs_frame = true;
                self.spawned.insert(pid, argv.iter().map(|a| a.to_string()).collect());
                if foot {
                    self.foot.started(pid, foot_file);
                }
                self.page_spawned(pid, argv);
                if let Some(p) = pipe {
                    self.prog_started(p, pid, argv, foot);
                }
                Some(pid)
            }
            Err(e) => {
                if let Some(p) = pipe {
                    self.prog_unused(p);
                }
                eprintln!("bitscomp: cannot start {cmd}: {e}");
                None
            }
        }
    }

    pub fn reap_children(&mut self) {
        // Every turn: a child that cannot be asked is kept and asked again, said once until every child answers.
        static WAIT: crate::report::Latch = crate::report::Latch::new();
        let mut ended = Vec::new();
        let mut unwaitable = None;
        self.children.retain_mut(|(c, _)| match c.try_wait() {
            Ok(Some(st)) => {
                ended.push((c.id(), st));
                false
            }
            Ok(None) => true,
            Err(e) => {
                unwaitable = Some(format!("pid {}: {e}", c.id()));
                true
            }
        });
        match unwaitable {
            Some(e) => WAIT.error("child.unwaitable", e),
            None => WAIT.works("child.unwaitable"),
        }
        for (pid, st) in ended {
            self.prog_ended(pid, st);
        }
        self.prog_tick();
        if self.spawned.len() > self.children.len() {
            let alive: Vec<u32> = self.children.iter().map(|(c, _)| c.id()).collect();
            if self.launches.retain_alive(|p| alive.contains(&p)) {
                self.needs_frame = true;
            }
            self.spawned.retain(|p, _| alive.contains(p));
            self.foot.retain(|p| alive.contains(&p));
            self.pages_reap();
        }
    }
}

/// The environment a started program gets on top of bitscomp's own: our Wayland socket, our X display (WY-3: when
/// Xwayland is set up; never one bitscomp inherited), none of bitscomp's EGL variables (WY-15: they name the Mesa tree,
/// which only bitscomp's own glibc may load, and its shader cache), then the settings' `spawn_env` (it wins).
fn child_env(c: &mut std::process::Command, socket: &str, display: Option<&str>, spawn_env: &[(String, String)]) {
    c.env("WAYLAND_DISPLAY", socket).env_remove("DISPLAY");
    if let Some(d) = display {
        c.env("DISPLAY", d);
    }
    for k in crate::mesa::GLES_ENV {
        c.env_remove(k);
    }
    for (k, v) in spawn_env {
        c.env(k, v);
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    /// A started program's environment has none of bitscomp's EGL variables, also ones set on it before.
    #[test]
    fn a_started_program_loses_every_egl_variable() {
        let mut c = std::process::Command::new("env");
        // As if bitscomp's own environment had them: an explicit value set earlier is removed as well.
        for k in crate::mesa::GLES_ENV {
            c.env(k, "/tree");
        }
        super::child_env(&mut c, "wayland-7", None, &[("FOO".into(), "bar".into())]);
        let envs: Vec<(&OsStr, Option<&OsStr>)> = c.get_envs().collect();
        for k in crate::mesa::GLES_ENV {
            assert!(envs.contains(&(OsStr::new(k), None)), "{k} not removed: {envs:?}");
        }
        assert!(envs.contains(&(OsStr::new("DISPLAY"), None)));
        assert!(envs.contains(&(OsStr::new("WAYLAND_DISPLAY"), Some(OsStr::new("wayland-7")))));
        assert!(envs.contains(&(OsStr::new("FOO"), Some(OsStr::new("bar")))));
    }

    /// A started program gets bitscomp's X display, not an inherited one, unless the settings' spawn_env names one.
    #[test]
    fn a_started_program_gets_bitscomps_x_display_only() {
        let mut c = std::process::Command::new("env");
        c.env("DISPLAY", ":99");
        super::child_env(&mut c, "wayland-7", Some(":3"), &[]);
        let envs: Vec<(&OsStr, Option<&OsStr>)> = c.get_envs().collect();
        assert!(envs.contains(&(OsStr::new("DISPLAY"), Some(OsStr::new(":3")))));
        let mut c = std::process::Command::new("env");
        super::child_env(&mut c, "wayland-7", Some(":3"), &[("DISPLAY".into(), ":5".into())]);
        assert!(c.get_envs().any(|e| e == (OsStr::new("DISPLAY"), Some(OsStr::new(":5")))), "spawn_env wins");
    }

    /// A program really started with that environment does not see an EGL variable bitscomp itself has.
    #[test]
    fn a_started_program_really_runs_without_them() {
        // bitscomp's own environment carries one (as `mesa::set_env` does); the child must not see it.
        let k = crate::mesa::GLES_ENV[0];
        let mut c = std::process::Command::new("env");
        c.env(k, "/tree");
        super::child_env(&mut c, "wayland-7", None, &[]);
        let out = c.output().expect("the build host has `env`");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.lines().any(|l| l.starts_with(&format!("{k}="))), "{k} leaked: {text}");
        assert!(text.lines().any(|l| l == "WAYLAND_DISPLAY=wayland-7"));
    }
}

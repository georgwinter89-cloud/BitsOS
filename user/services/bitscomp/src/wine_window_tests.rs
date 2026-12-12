//! Wave 63, fed by host/tests/wn/50-window.sh: the staged Wine's Notepad against bitscomp's App in this process (the
//! frame loop's dispatch and layout, no GPU: QEMU has none for bitscomp, DECISIONS 18.11.). Read from both ends of
//! the protocol, never from the picture or imitated keys (Georg 17.11.): bitscomp's state (the seat's keyboards of
//! Wine's client, the toplevel's decoration, its window geometry, the floating frame) and Wine's own log
//! (WAYLAND_DEBUG=client: what the driver asked and was answered; WINEDEBUG=trace+win: win32u's window and visible
//! rects). The script made the prefix (WN_PREFIX) and names the stage (WINE_STAGE) and the run folder (WN_RUN_DIR).

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecoMode;
use smithay::reexports::wayland_server::{Display, Resource};
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::xdg::XdgToplevelSurfaceData;

use crate::ClientState;
use crate::layout::{Place, Rect};
use crate::state::App;
use crate::win::Window;
use crate::wm::Action;

/// Wine's first window and each step after it; a step that makes no progress for this long has failed (Wine may
/// load fonts and the registry for a while on a cold start).
const STEP: Duration = Duration::from_secs(120);

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set: host/tests/wn/50-window.sh runs this test"))
}

struct Run {
    display: Display<App>,
    app: App,
    listener: UnixListener,
    wine: Child,
}

/// A failed step leaves no Wine behind: bwrap dies here, and `--die-with-parent` takes Notepad with it (the script
/// ends its wineserver).
impl Drop for Run {
    fn drop(&mut self) {
        if let Err(e) = self.wine.kill() {
            eprintln!("ending Wine's bwrap: {e}");
        }
        if let Err(e) = self.wine.wait() {
            eprintln!("waiting for Wine's bwrap: {e}");
        }
    }
}

impl Run {
    /// One turn of the frame loop: new clients, their requests, the layout, the answers.
    fn turn(&mut self) {
        while let Ok((stream, _)) = self.listener.accept() {
            let pid = crate::clients::peer_pid(&stream);
            let start = (pid > 0).then(|| crate::ending::start_time(pid)).flatten();
            let data = ClientState { pid, start, ..Default::default() };
            self.display.handle().insert_client(stream, Arc::new(data)).expect("Wine's connection");
        }
        self.display.dispatch_clients(&mut self.app).expect("dispatch");
        if self.app.layout_dirty {
            self.app.apply_layout();
        }
        // As after a frame (`frame_loop::after_frame`): the replaced buffers go back, so Wine can draw again.
        self.app.give_back();
        self.display.flush_clients().expect("flush");
        std::thread::sleep(Duration::from_millis(2));
    }

    /// Turns until `done` answers Some, Wine ended or `STEP` passed without it.
    fn until<T>(&mut self, what: &str, mut done: impl FnMut(&mut App) -> Option<T>) -> T {
        let since = Instant::now();
        loop {
            self.turn();
            if let Some(v) = done(&mut self.app) {
                return v;
            }
            if let Some(st) = self.wine.try_wait().expect("Wine's state") {
                panic!("Wine ended ({st}) before {what}; its log: {}/wine.log", env("WN_RUN_DIR"));
            }
            assert!(since.elapsed() < STEP, "no {what} after {} s; Wine's log: {}/wine.log", STEP.as_secs(), env("WN_RUN_DIR"));
        }
    }
}

fn notepad(app: &App) -> Option<Window> {
    app.all_windows().into_iter().find(|w| crate::ctl::names(w).0 == "notepad.exe" && crate::handlers::has_drawn(w))
}

/// (all configures answered, the decoration object made, its mode) of a toplevel.
fn xdg_state(w: &Window) -> (bool, bool, Option<DecoMode>) {
    let t = w.toplevel().expect("Notepad is an xdg toplevel");
    with_states(t.wl_surface(), |s| {
        let d = s.data_map.get::<XdgToplevelSurfaceData>().expect("xdg data").lock().expect("not poisoned");
        (d.pending_configures().is_empty(), d.initial_decoration_configure_sent, d.current.decoration_mode)
    })
}

/// "(l,t)-(r,b)" after `key` in a trace line, as (width, height).
fn rect_size(line: &str, key: &str) -> Option<(i32, i32)> {
    let s = &line[line.find(key)? + key.len()..];
    let s = s.trim_start().strip_prefix('(')?;
    let end = s.find(')')?;
    let (l, t) = s[..end].split_once(',')?;
    let s = s[end + 1..].strip_prefix("-(")?;
    let (r, b) = s[..s.find(')')?].split_once(',')?;
    let n = |v: &str| v.trim().parse::<i32>().ok();
    Some((n(r)? - n(l)?, n(b)? - n(t)?))
}

/// Wine's real Notepad with the rebuilt Wayland driver asks bitscomp for server-side decoration, takes keys, fills its
/// tile and its float takes Notepad's own size.
#[test]
#[ignore = "host/tests/wn/50-window.sh runs it: the Wine stage, bwrap and /dev/ntsync, about a minute"]
fn wine_notepad_asks_for_server_side_decoration_and_its_float_takes_its_size() {
    let (stage, run_dir, prefix) = (env("WINE_STAGE"), env("WN_RUN_DIR"), env("WN_PREFIX"));
    let xdg = format!("{run_dir}/xdg");
    std::fs::create_dir_all(&xdg).expect("the runtime folder");
    std::fs::set_permissions(&xdg, std::fs::Permissions::from_mode(0o700)).expect("its mode");
    let socket = format!("{xdg}/wayland-wf");
    match std::fs::remove_file(&socket) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("{socket}: {e}"),
        _ => {}
    }
    let listener = UnixListener::bind(&socket).expect("the Wayland socket");
    listener.set_nonblocking(true).expect("non-blocking accept");
    let display = Display::<App>::new().expect("display");
    let app = App::new(display.handle(), "wayland-wf".into(), (2560, 1440));
    let log = std::fs::File::create(format!("{run_dir}/wine.log")).expect("Wine's log");
    // As 05-stage.sh: a private /dev with the host's /dev/ntsync only (no GPU, disk or input device of this host).
    let wine = Command::new("bwrap")
        .args(["--die-with-parent", "--dev-bind", "/", "/", "--dev", "/dev", "--dev-bind", "/dev/ntsync", "/dev/ntsync"])
        .args(["env", "-i"])
        .arg("PATH=/usr/bin")
        .arg(format!("HOME={run_dir}/home"))
        .arg(format!("WINEPREFIX={prefix}"))
        .arg(format!("XDG_RUNTIME_DIR={xdg}"))
        .arg("WAYLAND_DISPLAY=wayland-wf")
        .arg("WAYLAND_DEBUG=client")
        .arg("WINEDEBUG=fixme-all,trace+win")
        .arg("WINEDLLOVERRIDES=mscoree,mshtml=")
        .arg("LANG=C.UTF-8")
        .arg(format!("LD_LIBRARY_PATH={stage}/lib"))
        .arg(format!("{stage}/bin/wine"))
        .arg("notepad")
        .stdin(Stdio::null())
        .stdout(log.try_clone().expect("the log twice"))
        .stderr(log)
        .spawn()
        .expect("bwrap with the staged Wine");
    let mut r = Run { display, app, listener, wine };
    let mut out = Vec::new();

    // Notepad's first frame, in a tile.
    let w = r.until("Notepad's window", |app| notepad(app).filter(|w| xdg_state(w).0));
    // Its tile's size: Wine applies the size of a tiled configure (also of the first, which it acks early).
    r.until("Notepad in its tile's size", |app| {
        let p = app.placements().into_iter().find(|p| p.win == w)?;
        let (c, g) = (app.content_rect(p.frame), w.geometry().size);
        (xdg_state(&w).0 && (c.w, c.h) == (g.w, g.h)).then_some(())
    });
    let client = w.toplevel().expect("toplevel").wl_surface().client().expect("Wine's client");
    let keyboards = r.app.seat.get_keyboard().expect("seat0's keyboard").client_keyboards(&client).count();
    let (_, decoration_made, mode) = xdg_state(&w);
    let tile = r.app.placements().into_iter().find(|p| p.win == w).expect("placed");
    let tile_content = r.app.content_rect(tile.frame);
    let tile_geo = w.geometry().size;
    writeln!(out, "tile content={}x{} geometry={}x{}", tile_content.w, tile_content.h, tile_geo.w, tile_geo.h).expect("out");

    // Floated as Ctrl+Alt+F does: the frame takes the size Notepad keeps (it ignores a size without states).
    r.app.act_on(Some(&w), Action::Float);
    let (float, geo) = r.until("Notepad's float settled", |app| {
        let p = app.placements().into_iter().find(|p| p.win == w)?;
        let c = app.content_rect(p.frame);
        let g = w.geometry().size;
        // Its frame around its own geometry, cut to the work area.
        let want = crate::layout::fit_in(app.frame_around(Rect { x: p.frame.x, y: p.frame.y, w: g.w, h: g.h }), app.area());
        let fits = (p.frame.w, p.frame.h) == (want.w, want.h);
        (matches!(p.place, Place::Floating { .. }) && xdg_state(&w).0 && fits).then_some((c, g))
    });
    writeln!(out, "float content={}x{} geometry={}x{}", float.w, float.h, geo.w, geo.h).expect("out");

    // BitsOS's close button: xdg_toplevel.close; an untouched Notepad ends without asking.
    crate::xwm::close(&w);
    let since = Instant::now();
    let ended = loop {
        r.turn();
        if let Some(st) = r.wine.try_wait().expect("Wine's state") {
            break st;
        }
        assert!(since.elapsed() < STEP, "Notepad did not end after xdg_toplevel.close");
    };
    std::fs::write(format!("{run_dir}/compositor.txt"), &out).expect("the compositor's side");

    let log = std::fs::read_to_string(format!("{run_dir}/wine.log")).expect("Wine's log");
    let lines: Vec<&str> = log.lines().collect();
    let has = |a: &str, b: &str| lines.iter().any(|l| l.contains(a) && l.contains(b));
    let requests = |a: &str, b: &str| lines.iter().any(|l| l.contains(" -> ") && l.contains(a) && l.contains(b));
    let events = |a: &str, b: &str| lines.iter().any(|l| !l.contains(" -> ") && l.contains(a) && l.contains(b));
    // win32u's rects (in the surface's pixels: the logical size times the preferred scale bitscomp gave Wine) of the
    // window whose visible rect is Notepad's geometry in the float.
    let scale = r.app.theme.scale;
    let px = ((geo.w as f64 * scale).round() as i32, (geo.h as f64 * scale).round() as i32);
    let near = |v: (i32, i32)| (v.0 - px.0).abs() <= 1 && (v.1 - px.1).abs() <= 1;
    let rects = lines
        .iter()
        .filter(|l| l.contains("get_visible_rect") && l.contains("-> visible_rect"))
        .filter_map(|l| Some((rect_size(l, "window")?, rect_size(l, "-> visible_rect")?)))
        .rfind(|(_, v)| near(*v));

    assert!(!has("Failed to parse default Xkb ruleset", ""), "xkbregistry read the layouts (rules/evdev.xml)");
    assert!(requests("wl_seat", ".get_keyboard("), "Wine took the seat's keyboard (its log)");
    assert!(keyboards >= 1, "bitscomp's seat holds a wl_keyboard of Wine's client");
    assert!(requests("zxdg_decoration_manager_v1", ".get_toplevel_decoration("), "Wine made a toplevel decoration");
    assert!(requests("zxdg_toplevel_decoration_v1", ".set_mode(2)"), "Wine asked for server-side decoration");
    assert!(events("zxdg_toplevel_decoration_v1", ".configure(2)"), "and was told server side");
    assert!(decoration_made && mode == Some(DecoMode::ServerSide), "bitscomp: decoration {decoration_made}, mode {mode:?}");
    assert_eq!((tile_geo.w, tile_geo.h), (tile_content.w, tile_content.h), "in a tile Notepad takes the tile's client part");
    assert!(requests("xdg_surface", &format!(".set_window_geometry(0, 0, {}, {})", geo.w, geo.h)), "Wine's own geometry {geo:?}");
    let (win, vis) = rects.unwrap_or_else(|| panic!("no win32u trace with a visible rect of {px:?} ({geo:?} at scale {scale})"));
    assert!(win.1 - vis.1 >= 15 && win.0 >= vis.0, "the window rect {win:?} holds a caption above the visible rect {vis:?}");
    assert!(ended.success(), "Notepad ended by itself after the close ({ended})");
}

//! bitscomp: BitsOS's Wayland compositor (V2-PLAN §8a.2), on V2's fbdev and evdev (WY-1a). It draws only on the GPU:
//! GLES through the Mesa tree's radeonsi, every frame straight into the screen's scanout windows (WY-17), with all
//! effects (WY-19), the hardware cursor (WY-11) and Xwayland with glamor (WY-3b). A machine without a render node has
//! no desktop: bitscomp ends with one line and the console keeps the screen (`mesa::gpu_or_why`).
//!
//! WY-4: never waits for a client (B4: `hung`, `answer`, `ending`, `veil`, the MCP tools in `mcp`).
//!
//! WY-5: the approved look (plan/spec/desktop.md): chrome, workspaces, start page, theme from settingsd, live.
//!
//! bitscomp [--fb PATH] [--socket NAME] [--stats SECS] [--user UID[:GID]]
//!          Every service link is always on, at the system's sockets: MCP, settingsd, the installer's confirmer
//!          (MC-9b), bitspkgd (PK-7a), bitssnap (REWIND), `assist serve` in the session (CL-3b, only the helper may
//!          answer, `assist_peer`) and the Xwayland started by the first X11 client (WY-3).
//! bitscomp ctl [--socket NAME] COMMAND...
//! bitscomp exec PPID PROGRAM [ARG]... (WY-7, internal: how bitscomp starts a program, `spawn`)
//! bitscomp licenses (the Exo 2 font licence, OFL 1.1)
//! bitscomp page ADDRESS (WY-5b: the window of a settings page, PK-7a: or of `programme/`; bitscomp draws its
//! content, `page_client`)

mod acquire;
mod bootmark;
mod alsa_ctl;
mod address;
mod confirm_note;
mod pdf_confine;
mod pdf_pages;
mod crash_note;
mod anim;
mod assist;
mod assist_app;
mod assist_client;
mod assist_ctl;
mod assist_desk;
#[cfg(test)]
mod assist_fake;
mod assist_draw;
mod assist_layout;
mod assist_level;
mod assist_menu;
mod assist_menu_app;
mod assist_menu_draw;
mod assist_paste;
mod assist_peer;
mod assist_route;
mod assist_serve;
mod assist_tree;
mod assist_views;
mod answer;
mod apply;
mod backend;
mod canvas;
mod chrome;
mod chrome_draw;
mod chrome_render;
mod fav_show;
mod client_state;
mod clients;
mod clip_read;
mod clip_relay;
mod clip_rooms;
mod ctl;
// EINS-D: the control socket's part for `bits` (user/tools/bits).
mod ctl_bits;
mod ctl_bits_card;
mod ctl_bits_clip;
mod ctl_bits_gate;
mod ctl_desk;
mod ctl_mouse;
mod cursor;
mod cursor_theme;
mod deco;
mod desk;
mod dmabuf;
mod drm_sync;
mod drop_root;
mod ending;
mod feld;
mod feld_app;
mod feld_draw;
mod feld_view;
mod float_follow;
mod foot;
mod swap_file;
mod symbols;
mod gpu_watch;
mod grab;
mod grant;
mod handlers;
mod header;
mod helpers;
mod hung;
mod cursor_surface;
mod hwcursor;
mod icon_png;
mod icon_jpeg;
mod icon_jpeg_scan;
mod input;
mod access_app;
mod access_dialog;
mod install_app;
mod perm_app;
mod install_dialog;
mod install_draw;
mod install_link;
mod ki;
mod ki_app;
mod leistung;
// DB4: the one memory (ctxd): habits, "Gerade passend", the page "Was BitsOS über dich gelernt hat".
mod gelernt;
mod gelernt_app;
mod habit_app;
mod habit_ask;
mod habit_client;
mod habit_hint;
mod habit_vorrang;
// DB3: the glue to foreign programs' trees (C3) and Durchblick's "Erklär mir das".
mod ui_fetch;
mod db_act;
mod desk_paste;
mod desk_write;
mod desk_write_app;
mod db_act_app;
mod db_act_draw;
mod db_app;
mod db_ctl;
mod db_draw;
mod db_input;
mod db_layout;
mod db_question;
mod db_settings;
mod db_shot;
mod db_ui;
mod db_worker;
mod passend;
mod leistung_app;
mod werhatwas;
mod werhatwas_app;
mod update_app;
mod update_page;
// Wave 70 (TB): the TV item in the top bar and the page "Fernseher-Sperre" (fritzd's link).
mod tv;
mod tv_app;
mod tv_draw;
mod tv_link;
mod tv_page;
mod tv_page_app;
// SYS-A: the program "System" (overview, measurements, task manager).
mod sys_act;
mod sys_amdgpu;
mod sys_app;
mod sys_chart;
mod sys_clip;
mod sys_ctl;
mod sys_draw;
mod sys_draw2;
mod sys_group;
mod sys_layout;
mod sys_limit;
mod sys_model;
mod sys_model2;
mod sys_model3;
mod sys_parse;
mod sys_report;
mod sys_ring;
mod sys_rules;
mod sys_sample;
mod sys_snap;
mod sys_sources;
mod sys_text;
mod sys_ui;
mod sys_view;
mod sys_wer;
mod ki_ask;
mod ki_guard;
mod ki_key;
mod ki_kinds;
mod ki_helpers;
mod ki_change;
mod ki_probe;
mod launch;
mod lock;
mod layout;
mod home;
mod min_close;
mod min_row;
mod ws_close;
mod library;
mod library_wine;
mod library_worker;
mod library_add;
mod library_drag;
mod library_facts;
mod library_steam;
mod library_twin;
mod library_search;
mod library_draw;
mod library_ui;
mod library_view;
mod minimize;
mod pad;
mod pad_app;
mod mcp;
mod mcp_start;
mod menu;
mod menu_draw;
mod menu_input;
mod mesa;
mod pacer;
mod playtime;
mod page;
mod page_anim;
mod page_anim_app;
mod page_anim_draw;
mod page_app;
mod page_app_ctl;
mod page_app_write;
mod page_start;
mod pwin;
mod page_client;
// Wave 60 and 61: the file view's modules (both looks), declared in files_mods.rs.
mod files_mods;
use files_mods::*;
mod page_confirm;
mod page_draw;
mod page_kind;
mod page_layout;
mod page_schema;
mod page_join;
mod page_paste;
mod page_rail;
mod page_tabs;
mod page_tabs_app;
mod page_view;
mod place;
mod room;
mod room_place;
mod switcher;
mod switcher_draw;
mod pointer;
mod pkg_client;
mod prog_end;
mod prog_note;
mod prog_note_draw;
mod programme;
mod programme_app;
mod programme_draw;
mod programme_layout;
mod programme_text;
mod programme_view;
mod rewind;
mod rewind_app;
mod rewind_draw;
mod rewind_view;
mod rundir;
mod paint;
mod readback;
mod recent_name;
mod release;
mod report;
mod animset;
mod fx;
mod frame_loop;
mod fx_gl;
mod render;
mod render_gl;
mod reveal;
mod ring;
mod session;
mod settings;
mod settings_write;
mod snap_client;
mod sofa;
mod sofa_app;
mod sofa_body;
mod sofa_draw;
mod sofa_focus;
mod sofa_header_draw;
mod sofa_io;
mod sofa_layout;
mod sofa_library_draw;
mod sofa_model;
mod sofa_music;
mod sofa_music_serve;
mod bench_serve;
mod sofa_quick;
mod sofa_quick_draw;
mod sofa_search;
mod sofa_search_app;
mod sofa_search_draw;
mod sofa_settings;
mod sofa_settings_draw;
mod sofa_start_draw;
mod sofa_tile_draw;
mod spawn;
mod spin;
mod spots;
mod start;
mod start_draw;
mod state;
mod stats;
mod status;
mod sudo_app;
mod sudo_dialog;
mod sudo_helper;
mod suggest;
mod syncobj;
mod tabs;
mod terminal;
mod text;
mod text_in;
// Wave 62 (PB): the file dialog's line to portald and xdg-foreign's exporter for the dialog's parent.
mod portal_ask;
mod portal_link;
mod xdg_foreign;
mod gpu_side;
use gpu_side::{GpuSide, aim_frame, leave_gpu};
mod theme;
mod theme_auto;
// DB1 (Durchblick): the desktop as a list (ctl ui, ui-act, ui-history; MCP ui_list, ui_act).
mod ui_act;
mod ui_client;
mod ui_ctl;
mod ui_desk;
mod ui_history;
mod ui_keys;
mod ui_mcp;
mod ui_page;
mod ui_reg;
mod ui_sofa;
mod ui_stack;
mod veil;
mod win;
mod win_alone;
#[cfg(test)]
mod wine_window_tests;
mod wm;
#[cfg(test)]
mod wl_test_client;
mod xconn;
mod xproto;
mod xsel;
mod xsel_serve;
mod xwayland;
mod xwm;
mod zones;

use std::io::Write;
use std::os::fd::AsFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::signals::{Signal, Signals};
use smithay::reexports::calloop::{EventLoop, Interest, LoopHandle, Mode, PostAction};
use smithay::reexports::wayland_server::Display;
use smithay::wayland::socket::ListeningSocketSource;

use backend::fbdev::Fbdev;
use state::App;

pub use client_state::ClientState;

/// How often the loop looks whether a late frame's GPU work has ended (`render_gl::GPU_WAIT` ran out).
const GPU_POLL: Duration = Duration::from_millis(20);

struct Args {
    fb: String,
    socket: String,
    stats_every: Option<u64>,
    /// WY-7: whom a root bitscomp runs as once its devices are open (`drop_root`; 0 keeps root).
    user: (u32, u32),
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut a = Args {
        fb: "/dev/fb0".into(),
        socket: "wayland-bits-0".into(),
        stats_every: None,
        user: drop_root::DESKTOP,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut val = || it.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--fb" => a.fb = val()?,
            "--socket" => a.socket = val()?,
            "--stats" => a.stats_every = Some(val()?.parse().map_err(|_| "--stats SECS")?),
            "--user" => a.user = drop_root::parse_user(&val()?)?,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(a)
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    // AS-4: the build's drawing of a set's still start picture (`cargo xtask animset-stills`), before any thread.
    if argv.first().map(String::as_str) == Some("animset-still") {
        std::process::exit(chrome_render::boot_still::run(&argv[1..]));
    }
    // GS-1: the start's marks (/dev/kmsg is opened while the console's start is still root).
    bootmark::begin();
    if argv.first().map(String::as_str) == Some("licenses") {
        print!("The interface fonts built into bitscomp (SIL Open Font License 1.1):\n\n{}", text::LICENCE);
        return;
    }
    if argv.first().map(String::as_str) == Some("exec") {
        std::process::exit(spawn::exec_child(&argv[1..]));
    }
    // Georg 08.12.: a program's PDF made into pictures, a process of its own (pwin/pages.rs).
    if argv.first().map(String::as_str) == Some(pdf_pages::WORD) {
        std::process::exit(pdf_pages::run(&argv[1..]));
    }
    if argv.first().map(String::as_str) == Some("page") {
        std::process::exit(page_client::run(argv.get(1).map_or("einstellungen", String::as_str), argv.get(2..).unwrap_or(&[])));
    }
    if argv.first().map(String::as_str) == Some("ctl") {
        let (socket, rest) = match argv.get(1).map(String::as_str) {
            // decision for Georg, cleanup-survey.md: `--socket` without a name looks for `.ctl` (ends "No such file").
            Some("--socket") => (argv.get(2).cloned().unwrap_or_default(), &argv[3.min(argv.len())..]),
            _ => ("wayland-bits-0".to_string(), &argv[1..]),
        };
        match ctl::send(&socket, &rest.join(" ")) {
            Ok(out) => print!("{out}"),
            Err(e) => {
                eprintln!("bitscomp ctl: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    // B6: the desktop's events, while a console start is still root (/dev/kmsg).
    report::init();
    let args = parse_args(&argv).unwrap_or_else(|e| report::exit(2, &e));
    // Before anything is opened: without a render node there is no desktop, and the console keeps the screen.
    let node = mesa::gpu_or_why(dmabuf::render_device().1.as_deref(), |n| gpu_watch::look_within(n, Duration::from_secs(1))).unwrap_or_else(|why| report::exit(NO_GPU_EXIT, &why));
    // The tree's EGL, while bitscomp has one thread.
    mesa::set_env();
    // W67: its end, why in plain words, is its last line in the journal.
    match run(args, node) {
        Ok(why) => report::exit(0, why),
        Err(why) => report::exit(1, &why),
    }
}

/// bitscomp's exit status on a machine without a GPU render node: it ended before it touched the screen.
const NO_GPU_EXIT: i32 = 69;

/// The desktop until it ends: the end asked for (its plain words), or the error that ended it.
fn run(args: Args, node: String) -> Result<&'static str, String> {
    let Devices { mut event_loop, mut backend, grant, rundir } = open_devices(&args)?;
    let handle = event_loop.handle();
    let Sockets { mut display, dh, ctl_path, mut pacer } = wire_sockets(&args, &handle)?;
    let mut app = App::new(dh, args.socket.clone(), backend.size());
    app.grant = grant;
    start_services(&mut app, &handle, &rundir, &args.socket)?;
    desktop_env(&mut app, &handle, &node, &mut backend, &rundir);
    let (period, phase) = backend.pacing().unwrap_or((pacer::DEFAULT_PERIOD, Duration::ZERO));
    app.refresh = period;
    let mut comp = render::make(&app)?;
    bootmark::mark("renderer_up");
    backend::scanout::start(&mut backend, &mut *comp).map_err(|e| format!("scanout: {e}"))?;
    dmabuf::init(&mut app, &*comp, handle.clone());
    let mut gpu = GpuSide::new(node);
    start_line(&args.socket, &rundir, &ctl_path, &backend, period, &*comp);

    let mut pace = frame_loop::Pace { next_frame: pacer::now(), period, phase, gpu_late: false };
    let mut next_stats = Instant::now();
    // Why the desktop ends on its own (a lost GPU, windows that cannot be taken again): said at the end.
    let mut ended: Option<String> = None;
    let mut guard = spin::Guard::default();
    let mut missed = clients::Missed::default();
    while !app.quit {
        let mono_now = frame_loop::sleep_until_due(&mut app, &gpu, &pace, &mut guard, &mut pacer);
        // An error here ends the desktop through the clean-up below too, so the screen is handed back.
        if let Err(e) = event_loop.dispatch(Some(Duration::from_secs(1)), &mut app) {
            ended = Some(format!("the event loop: {e}"));
            break;
        }
        frame_loop::take_what_came(&mut display, &mut app, &mut *comp, &mut missed, mono_now);
        let now = Instant::now();
        let mono = pacer::now();
        frame_loop::tick(&mut app, mono);
        if let Err(e) = frame_loop::frame_if_due(&mut app, &mut backend, &mut *comp, &gpu, &mut pace, mono) {
            ended = Some(e);
            break;
        }
        if let Err(e) = frame_loop::after_frame(&mut app, &mut comp, &mut backend, &mut gpu, &mut pace) {
            ended = Some(e);
            break;
        }
        if let Some(every) = args.stats_every
            && now >= next_stats
        {
            eprintln!("bitscomp stats: {}", app.stats.report());
            next_stats = now + Duration::from_secs(every);
        }
    }
    let late = pace.gpu_late;
    drop(gpu);
    rundir::remove_if_there(&ctl_path, "ctl.socket_unremoved");
    app.files.close();
    app.pwin.close();
    app.dialogs.close();
    spawn::end_children(&mut app.children);
    // WY-11: the hardware cursor off while bitscomp still holds the screen.
    app.cursor.shutdown();
    // The fbdev back end gives the console back here.
    drop(backend);
    let (leave, end) = after_loop(ended, late);
    if leave {
        std::mem::forget(comp);
    }
    end
}

/// The end after the loop: whether the renderer is left instead of torn down, and the end to say. A renderer on a GPU
/// that may not answer, lost or with a frame's work still unfinished (W67 waits for late work without a limit), is
/// never dropped: its teardown (eglDestroyContext) would wait on the driver, and bitscomp would never end.
fn after_loop(ended: Option<String>, late: bool) -> (bool, Result<&'static str, String>) {
    match ended {
        Some(why) => (true, Err(why)),
        None if late => (true, Ok("asked to end while a frame's GPU work was still unfinished; the renderer is left, not torn down")),
        None => (false, Ok("asked to end (Strg+Alt+Q or a signal)")),
    }
}

/// The event loop, the screen and the rundir, as the user a root start drops to.
struct Devices {
    event_loop: EventLoop<'static, App>,
    backend: Fbdev,
    grant: Option<grant::Grant>,
    rundir: std::path::PathBuf,
}

/// The screen and the kernel log opened (while a console start is still root), then the drop to the desktop user
/// and its rundir.
fn open_devices(args: &Args) -> Result<Devices, String> {
    // WY-7: a root start (the console) runs as the desktop user once its devices are open (`drop_root`).
    let drop_to = drop_root::plan(drop_root::euid(), args.user);
    // Before any thread exists (set_var); made and checked after the drop, as the user.
    let rundir = rundir::select(drop_to.map(|(uid, _)| uid));
    let event_loop: EventLoop<'static, App> = EventLoop::try_new().map_err(|e| e.to_string())?;
    // A plain kill ends like Strg+Alt+Q, so the socket files and the started programs are cleaned up.
    // Blocked here, before the back end starts threads, so every thread inherits the mask.
    let signals = Signals::new(&[Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP]).map_err(|e| e.to_string())?;
    event_loop.handle().insert_source(signals, |_, _, app| app.quit = true).map_err(|e| e.to_string())?;
    let backend = Fbdev::new(&args.fb, &event_loop.handle())?;
    // The grant needs the screen's holder, which the back end just became (and root's fb0 open, when dropping).
    let grant = grant::Grant::request(&args.fb);
    if let Some((uid, gid)) = drop_to {
        // Still root: a stale root-owned lock or font cache of an older root run can be probed and cleared.
        rundir::clear_foreign(&rundir, &args.socket, uid);
        // SYS-A: the session's RLIMIT_NICE (the task manager's Vorrang), set while root may still raise it.
        if let Err(e) = sys_limit::session_nice() {
            eprintln!("bitscomp: RLIMIT_NICE {} for the session not set: {e}", sys_limit::SESSION);
        }
        drop_root::drop_to(uid, gid).map_err(|e| format!("giving up root for uid {uid}: {e} (--user 0 runs as root on purpose)"))?;
        user_env(uid);
        eprintln!("bitscomp: devices open, now running as uid {uid} gid {gid}");
    }
    // The shader cache in the desktop user's home on the data volume, before the first EGL display.
    mesa::set_shader_cache(&helpers::home(drop_root::euid()));
    rundir::ensure(&rundir)?;
    Ok(Devices { event_loop, backend, grant, rundir })
}

/// The Wayland display with its socket, the control socket and the frame timer, each a source of the loop.
struct Sockets {
    display: Display<App>,
    dh: smithay::reexports::wayland_server::DisplayHandle,
    ctl_path: std::path::PathBuf,
    pacer: pacer::Pacer,
}

fn wire_sockets(args: &Args, handle: &LoopHandle<'static, App>) -> Result<Sockets, String> {
    let mut display: Display<App> = Display::new().map_err(|e| e.to_string())?;
    let dh = display.handle();
    let socket = ListeningSocketSource::with_name(&args.socket).map_err(|e| format!("socket {}: {e}", args.socket))?;
    let h2 = handle.clone();
    handle.insert_source(socket, move |stream, _, app| accept_client(&h2, app, stream)).map_err(|e| e.to_string())?;
    // The display's own epoll wakes the loop too; the clients are dispatched every turn (`clients`).
    let display_fd = display.backend().poll_fd().try_clone_to_owned().map_err(|e| format!("display fd: {e}"))?;
    handle
        .insert_source(Generic::new(display_fd, Interest::READ, Mode::Level), |_, _, app| {
            app.woke.display += 1;
            Ok(PostAction::Continue)
        })
        .map_err(|e| e.to_string())?;
    let ctl_path = ctl::listen(handle, &args.socket).map_err(|e| format!("control socket: {e}"))?;
    let pacer = pacer::Pacer::new()?;
    let timer = pacer.fd().try_clone_to_owned().map_err(|e| format!("timerfd: {e}"))?;
    handle
        .insert_source(Generic::new(timer, Interest::READ, Mode::Level), |_, fd, app| {
            app.woke.timer += 1;
            pacer::drain(fd.as_fd());
            Ok(PostAction::Continue)
        })
        .map_err(|e| e.to_string())?;
    Ok(Sockets { display, dh, ctl_path, pacer })
}

/// A new Wayland client: its pid and start time from the socket, and the watch on its socket (`clients`).
fn accept_client(handle: &LoopHandle<'static, App>, app: &mut App, stream: std::os::unix::net::UnixStream) {
    let watch = clients::duplicate(&stream);
    let pid = clients::peer_pid(&stream);
    let start = (pid > 0).then(|| ending::start_time(pid)).flatten();
    let data = ClientState { watch: watch.clone(), pid, start, ..Default::default() };
    match app.dh.insert_client(stream, Arc::new(data)) {
        Ok(client) => {
            if let Some(w) = watch {
                clients::watch(handle, w, client.id());
            }
        }
        Err(e) => report::error("client.insert_failed", format!("pid {pid}: {e}")),
    }
}

/// Every service link and thread of the session, in this order.
fn start_services(app: &mut App, handle: &LoopHandle<'static, App>, rundir: &std::path::Path, socket: &str) -> Result<(), String> {
    mcp::start(handle, mcpreg::DEFAULT_SOCKET.into())?;
    // The installer's confirmer: its peer must be the boot's bitsinstall as root.
    install_link::start(handle, install_link::SOCKET.into())?;
    // PM-3: permd's questions about programs: its peer must be /bin/permd as root.
    install_link::start_link(handle, install_link::PERM_SOCKET.into(), install_link::Peer::Permd)?;
    settings::start(handle, settings::SOCKET.into())?;
    match settings_write::start(handle, settings::SOCKET.into()) {
        Ok(w) => app.settings_writer = Some(w),
        Err(e) => eprintln!("bitscomp: {e} (the settings page shows values only)"),
    }
    // STB: the settings pages' root helper (sudo; a thread per change).
    match sudo_helper::start(handle) {
        Ok(h) => app.sudo_helper = Some(h),
        Err(e) => eprintln!("bitscomp: sudo helper: {e} (system settings stay unchanged)"),
    }
    app.files.socket = files_page::open(handle, socket);
    // FP-1: the program windows' socket, their pictures' thread and the way back from their services' threads.
    app.pwin.socket = pwin::link::open(handle, socket);
    app.pwin_images_start(handle);
    app.pwin_work_start(handle);
    app.dialogs_open(handle, socket);
    // PK-7a: the "Programme" page's client (a thread per request; nothing is asked before a page opens).
    app.prog_client = Some(pkg_client::start(handle, pkg_client::SOCKET.into())?);
    // REWIND: "Zurückspulen"'s client (a thread per request; a list once a minute for the strip's button).
    app.snap_client = Some(snap_client::start(handle, snap_client::SOCKET.into())?);
    // CL-5: "Testen" on the page "KI" (a thread per test; nothing runs before Georg clicks it).
    match ki_probe::start(handle, drop_root::euid()) {
        Ok(p) => app.ki.prober = Some(p),
        Err(e) => eprintln!("bitscomp: ki: no channel for the provider tests: {e} (the page says so)"),
    }
    // CL-3b: the assistant's socket (two threads of its own; the sidebar draws from the model they fill), guarded
    // (`assist_peer`): only the helper may answer there.
    let assist_guard = std::sync::Arc::new(assist_peer::Guard::new(std::path::Path::new(assist_serve::EXE), drop_root::euid()));
    // The desktop starts without the assistant too: its sidebar then stays as it was.
    match assist_client::start(handle, assist_client::socket(rundir), Some(assist_guard.clone())) {
        Ok(c) => app.assist_client = Some(c),
        Err(e) => eprintln!("bitscomp: {e} (no conversation in the sidebar)"),
    }
    session::start(handle, app, rundir)?;
    // PK-L1a: the program index (its own thread; a failure leaves the built-in programs).
    if let Err(e) = library::start(handle, library::Roots::system(), |app: &mut App, ix| {
        app.library = ix;
        app.chrome_dirty();
        // FP-1: the services of the program windows the library names (once per session each).
        app.pwin_serve(drop_root::euid());
    }) {
        eprintln!("bitscomp: library: {e} (only the built-in programs)");
    }
    // GM-6b: the play-time file's thread and the music player's (the sofa mode's Start and Bibliothek).
    app.sofa_body_start(handle);
    // GM-6c: the quick menu's thread (volume, outputs, the pad's battery, the power request).
    app.sofa_io_start(handle, true);
    // SELFOPT-1: the page "Leistung"'s data (its own thread).
    app.leistung_start(handle);
    // DB4: what Georg does goes to ctxd; what it learned comes back.
    app.habit_start(handle);
    // DB3: foreign programs' trees come from a thread.
    app.ui_fetch_start(handle);
    app.db_start(handle);
    app.desk_write_start(handle);
    app.prog_start_loop(handle);
    // DB2: the page "Wer hat was gemacht"'s data from bitsaccess (its own thread).
    app.wer_start(handle);
    // UPDATE: the page "Aktualisieren" talks to bitspkgd on its own thread.
    app.upd_start(handle, pkg_client::SOCKET.into());
    // Wave 70 (TB): fritzd's state for the TV item, its commands on a thread of their own.
    app.tv_start(handle);
    // VB-1: "Version N läuft. Bestätigen?" while the kernel asks.
    app.confirm_start(handle, pkg_client::SOCKET.into());
    // GPY-PASTE: a paste into a page's field comes back from its reading thread.
    app.page_paste_start(handle);
    // SYS-A: the program "System"'s sampler (asleep until a System window opens).
    app.sys_start(handle);
    // INT-GM6 (GM-6m's change request 1): the music player of this session.
    sofa_music_serve::start(drop_root::euid());
    // SELFOPT-1: the nightly benchmark runner of this session (it measures only when Georg switched it on).
    bench_serve::start(drop_root::euid(), socket);
    // CL-3b: the assistant's helper of this session.
    assist_serve::start(drop_root::euid(), assist_guard);
    Ok(())
}

/// Xwayland on demand, the pointer, and what the started programs get (their environment, foot's colours).
fn desktop_env(app: &mut App, handle: &LoopHandle<'static, App>, node: &str, backend: &mut Fbdev, rundir: &std::path::Path) {
    app.xwayland = xwayland::setup(handle, xwayland::DEFAULT_EXE, node);
    // WY-11: the hardware cursor; the first image tells whether it works (else the frames draw the pointer).
    app.cursor.hw = backend.hw_cursor();
    app.cursor_sync();
    app.spawn_env = terminal::prepare(rundir);
    app.crash_note(rundir);
    terminal::cursor_env(report::env, &mut app.spawn_env, app.cursor.size);
    app.foot.path = Some(foot::path(rundir));
    app.foot_sync();
    if !app.spawn_env.is_empty() {
        let set: Vec<String> = app.spawn_env.iter().map(|(k, v)| format!("{k}={v}")).collect();
        eprintln!("bitscomp: started programs also get {}", set.join(" "));
    }
}

/// The start line on stdout that the console and the tools read (one flush).
fn start_line(socket: &str, rundir: &std::path::Path, ctl_path: &std::path::Path, backend: &Fbdev, period: Duration, comp: &dyn render::Composer) {
    println!(
        "WAYLAND_DISPLAY={} XDG_RUNTIME_DIR={} control={} pid={} size={}x{} refresh_us={} renderer={}",
        socket,
        rundir.display(),
        ctl_path.display(),
        std::process::id(),
        backend.size().0,
        backend.size().1,
        period.as_micros(),
        comp.renderer()
    );
    if let Err(e) = std::io::stdout().flush() {
        report::error("start.line_unflushed", e);
    }
}

/// HOME, USER and LOGNAME of the user a root start dropped to (passwd, else HOME=/ as V2 gives uid 1000), so the
/// started programs and fontconfig do not look into root's home. Called while bitscomp has one thread.
fn user_env(uid: u32) {
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_else(|e| {
        if !report::not_found(&e) {
            report::error("start.passwd_unread", e);
        }
        String::new()
    });
    let (name, home) = drop_root::passwd_entry(&passwd, uid).unwrap_or_else(|| (String::new(), "/".into()));
    // SAFETY: called before the event loop, session, settings or MCP threads exist; no thread reads the
    // environment concurrently.
    unsafe {
        std::env::set_var("HOME", &home);
        if !name.is_empty() {
            std::env::set_var("USER", &name);
            std::env::set_var("LOGNAME", &name);
        }
    }
}

#[cfg(test)]
mod tests {
    /// Asked to end while a frame's GPU work is unfinished, the renderer is left like a lost one, and the end says so.
    /// Fails if that end drops the renderer: its teardown waits on a GPU that has not answered, so after Strg+Alt+Q in
    /// a jam bitscomp never ends, its exit line never comes, and it keeps the render node.
    #[test]
    fn an_end_with_late_gpu_work_leaves_the_renderer() {
        let (leave, end) = super::after_loop(None, true);
        assert!(leave);
        assert!(end.is_ok_and(|w| w.contains("still unfinished")));
        assert_eq!(super::after_loop(None, false), (false, Ok("asked to end (Strg+Alt+Q or a signal)")));
        assert_eq!(super::after_loop(Some("gpu: lost".into()), false), (true, Err("gpu: lost".into())));
    }
}

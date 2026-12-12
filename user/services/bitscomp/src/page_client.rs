//! WY-5b: `bitscomp page ADDRESS`, the window of a settings page. bitscomp draws the page itself (`page_draw`,
//! at the output's scale, from its own theme and settings values); this small client only gives the page a real
//! xdg toplevel, so tabs, tiles, workspaces, the session and the window list treat it like any other window. It
//! maps a 1x1 buffer (the compositor paints over the whole content), answers pings and ends on close or when
//! the connection goes. Pure Rust wayland-client (no libwayland on V2), as wyclient. The window still honours
//! each configured size (xdg-shell): wp_viewporter stretches the one pixel to it and the window geometry says
//! it, so every size, hit box and capture of the window is the tile's and no tile-sized buffer is needed.
//! Wave 60: the window is files_wl's, which the file view's process (`bitscomp page dateien`) shares; only the
//! file view binds the seat and the clipboard (bitscomp takes a page's clicks and keys itself).
//! FP-1: a program window (`bitscomp page program ID APP_ID TITLE`) is such a window too, with the library entry's
//! app id and name, so the launcher and the window list know it as that program's.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use wayland_client::{Connection, EventQueue};

use crate::files_wl::{In, Wl};
use crate::page_kind::PageKind;

pub(crate) fn memfd() -> std::io::Result<OwnedFd> {
    // SAFETY: memfd_create with a NUL-terminated name; the fd is checked and owned below.
    let fd = unsafe { libc::memfd_create(c"bitscomp-page".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` was just made and is owned by nobody else.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: ftruncate on our own fd to one XRGB pixel.
    if unsafe { libc::ftruncate(fd.as_raw_fd(), 4) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(fd)
}

/// Runs the page window for `address` (the words after it: `rest`) until it is closed; the exit code for main.
pub fn run(address: &str, rest: &[String]) -> i32 {
    if PageKind::of_address(address) == PageKind::Files {
        return crate::files_proc::run(rest);
    }
    let kind = PageKind::of_address(address);
    let named = match kind {
        PageKind::Program => match crate::pwin::page::of_argv(&rest.iter().map(String::as_str).collect::<Vec<_>>()) {
            Some((of, title)) => Ok((of.app_id, title)),
            None => Err("a program window needs its id, app id and title".to_string()),
        },
        _ => Ok((kind.app_id().to_string(), kind.title().to_string())),
    };
    match named.and_then(|(app_id, title)| serve(address, kind, &app_id, &title)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("bitscomp page {address}: {e}");
            1
        }
    }
}

/// A page's window of `kind` on connection `conn`, mapped: the connection, its queue and the window's state.
pub fn window_on(conn: Connection, kind: PageKind, title: &str) -> Result<(Connection, EventQueue<Wl>, Wl), String> {
    window_as(conn, kind, kind.app_id(), title)
}

/// The same with an app id of its own (a program window's).
fn window_as(conn: Connection, kind: PageKind, app_id: &str, title: &str) -> Result<(Connection, EventQueue<Wl>, Wl), String> {
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());
    let mut st = Wl::default();
    st.input = kind == PageKind::Files;
    queue.roundtrip(&mut st).map_err(|e| e.to_string())?;
    let (Some(comp), Some(wm)) = (st.compositor.clone(), st.wm.clone()) else {
        return Err("the compositor lacks wl_compositor or xdg_wm_base".into());
    };
    if st.shm.is_none() {
        return Err("the compositor lacks wl_shm".into());
    }
    let surface = comp.create_surface(&qh, ());
    let xdg = wm.get_xdg_surface(&surface, &qh, ());
    let top = xdg.get_toplevel(&qh, ());
    st.viewport = st.viewporter.as_ref().map(|v| v.get_viewport(&surface, &qh, ()));
    if st.viewport.is_none() {
        eprintln!("bitscomp page: no wp_viewporter: the buffer stays 1x1 (window geometry only)");
    }
    st.xdg = Some(xdg);
    top.set_app_id(app_id.into());
    top.set_title(title.into());
    surface.commit();
    st.surface = Some(surface);
    st.top = Some(top);
    Ok((conn, queue, st))
}

fn serve(address: &str, kind: PageKind, app_id: &str, title: &str) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("no Wayland display: {e}"))?;
    let (_conn, mut queue, mut st) = window_as(conn, kind, app_id, title)?;
    // The address is in our argv (bitscomp reads it from what it started); printed for the log only.
    eprintln!("bitscomp page {address}: mapped");
    loop {
        queue.blocking_dispatch(&mut st).map_err(|e| e.to_string())?;
        if let Some(e) = st.fatal.take() {
            return Err(e);
        }
        if st.events.drain(..).any(|e| e == In::Close) {
            return Ok(());
        }
    }
}

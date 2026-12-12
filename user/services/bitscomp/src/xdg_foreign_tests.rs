//! Wave 62 (PB): xdg-foreign's exporter against bitscomp's App with a real Wayland client over a socket pair:
//! a toplevel's handle names its window, each export gets a new handle, a destroyed export or an unknown handle
//! names nothing. `with_window` is portal_link's rig too.

use std::os::unix::net::UnixStream;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use smithay::reexports::wayland_server::Display;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exported_v2::{self, ZxdgExportedV2};
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exporter_v2::ZxdgExporterV2;

use crate::files_wl::In;
use crate::page_kind::PageKind;
use crate::state::App;

#[derive(Default)]
struct Ex {
    exporter: Option<ZxdgExporterV2>,
    handles: Vec<String>,
}

impl Dispatch<WlRegistry, ()> for Ex {
    fn event(st: &mut Ex, reg: &WlRegistry, e: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Ex>) {
        if let wl_registry::Event::Global { name, interface, .. } = e
            && interface == "zxdg_exporter_v2"
        {
            st.exporter = Some(reg.bind(name, 1, qh, ()));
        }
    }
}

impl Dispatch<ZxdgExporterV2, ()> for Ex {
    fn event(_: &mut Ex, _: &ZxdgExporterV2, _: <ZxdgExporterV2 as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Ex>) {}
}

impl Dispatch<ZxdgExportedV2, ()> for Ex {
    fn event(st: &mut Ex, _: &ZxdgExportedV2, e: zxdg_exported_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Ex>) {
        if let zxdg_exported_v2::Event::Handle { handle } = e {
            st.handles.push(handle);
        }
    }
}

/// What the client side was told to do next.
pub(crate) enum Step {
    /// Export the window's toplevel once more.
    Export,
    /// Destroy the first export.
    Unexport,
    End,
}

/// A client's toplevel on `app` (pid: this test process): `server` runs on the App each turn with what the client
/// sent (each new handle, then None while idle) and answers what the client does next.
pub(crate) fn with_window(name: &str, mut server: impl FnMut(&mut App, Option<String>) -> Option<Step>) -> App {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let mut d = Display::<App>::new().unwrap();
    let mut app = App::new(d.handle(), name.into(), (2560, 1440));
    d.handle().insert_client(ours, Arc::new(crate::ClientState { pid: std::process::id() as i32, ..Default::default() })).unwrap();
    let (said_tx, said_rx) = mpsc::channel::<String>();
    let (step_tx, step_rx) = mpsc::channel::<Step>();
    let client = std::thread::spawn(move || {
        let conn = Connection::from_socket(theirs).unwrap();
        let (conn, mut q, mut wl) = crate::page_client::window_on(conn, PageKind::Files, "Fenster").unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !wl.events.iter().any(|e| matches!(e, In::Size(..))) {
            assert!(Instant::now() < end, "no configure");
            q.roundtrip(&mut wl).unwrap();
        }
        let mut xq = conn.new_event_queue::<Ex>();
        let xh = xq.handle();
        conn.display().get_registry(&xh, ());
        let mut ex = Ex::default();
        xq.roundtrip(&mut ex).unwrap();
        let exporter = ex.exporter.clone().expect("bitscomp offers zxdg_exporter_v2");
        let surface = wl.surface.clone().unwrap();
        let mut exported: Vec<ZxdgExportedV2> = Vec::new();
        loop {
            match step_rx.recv().unwrap() {
                Step::Export => {
                    exported.push(exporter.export_toplevel(&surface, &xh, ()));
                    let n = ex.handles.len();
                    while ex.handles.len() == n {
                        assert!(Instant::now() < end, "no handle");
                        xq.roundtrip(&mut ex).unwrap();
                    }
                    said_tx.send(ex.handles[n].clone()).unwrap();
                }
                Step::Unexport => {
                    exported.remove(0).destroy();
                    xq.roundtrip(&mut ex).unwrap();
                    said_tx.send(String::new()).unwrap();
                }
                Step::End => return,
            }
            q.roundtrip(&mut wl).unwrap();
        }
    });
    let end = Instant::now() + Duration::from_secs(20);
    // A step is out until the client says it is done.
    let mut busy = false;
    while !client.is_finished() {
        assert!(Instant::now() < end, "the client did not finish");
        d.dispatch_clients(&mut app).unwrap();
        if app.layout_dirty {
            app.apply_layout();
        }
        d.flush_clients().unwrap();
        let said = said_rx.try_recv().ok();
        busy &= said.is_none();
        if !busy && !app.all_windows().is_empty()
            && let Some(s) = server(&mut app, said)
        {
            step_tx.send(s).unwrap();
            busy = true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    client.join().unwrap();
    app
}

/// An exported toplevel's handle names its window, each export has a handle of its own (32 hex digits), a
/// destroyed export and an unknown handle name nothing.
#[test]
fn a_handle_names_its_window_until_its_export_goes() {
    let mut handles: Vec<String> = Vec::new();
    let mut started = false;
    with_window("wl-foreign", |app, said| {
        match (std::mem::replace(&mut started, true), said) {
            (false, _) => Some(Step::Export),
            (_, Some(h)) if handles.is_empty() => {
                assert!(h.len() == 32 && h.chars().all(|c| c.is_ascii_hexdigit()), "{h}");
                let s = app.foreign.surface_of(&h).expect("the handle names a surface").clone();
                let w = app.find_window(&s).expect("the surface is the window's");
                assert_eq!(app.dialog_window(&format!("wayland:{h}"), 0), Some((w, true)), "the parent by its handle");
                assert!(app.foreign.surface_of("0123456789abcdef0123456789abcdef").is_none(), "an unknown handle");
                handles.push(h);
                Some(Step::Export)
            }
            (_, Some(h)) if handles.len() == 1 => {
                assert_ne!(h, handles[0], "a new handle for each export");
                assert!(app.foreign.surface_of(&h).is_some() && app.foreign.surface_of(&handles[0]).is_some());
                handles.push(h);
                Some(Step::Unexport)
            }
            (_, Some(gone)) if gone.is_empty() => {
                assert!(app.foreign.surface_of(&handles[0]).is_none(), "the destroyed export's handle names nothing");
                assert!(app.foreign.surface_of(&handles[1]).is_some(), "the other export stays");
                assert_eq!(app.dialog_window(&format!("wayland:{}", handles[0]), u32::MAX).map(|(_, p)| p), None, "nor its window, and no pid matches");
                Some(Step::End)
            }
            _ => None,
        }
    });
    assert_eq!(handles.len(), 2);
}

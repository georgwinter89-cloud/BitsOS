//! Tests only: a real Wayland client (wayland-client over a socket pair) against bitscomp's App in the same
//! process, the server dispatched and laid out as in the frame loop, the client on its own thread. `ask` lets the
//! client read the server's state between its steps.

use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use smithay::reexports::wayland_server::Display;
use wayland_client::protocol::{wl_buffer, wl_compositor, wl_keyboard, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface};
use wayland_client::protocol::{wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::xdg::decoration::zv1::client::{zxdg_decoration_manager_v1, zxdg_toplevel_decoration_v1};
use wayland_protocols::xdg::shell::client::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base};

use crate::ClientState;
use crate::state::App;

#[derive(Default)]
pub struct Seen {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm: Option<xdg_wm_base::XdgWmBase>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    seat: Option<wl_seat::WlSeat>,
    data_manager: Option<wl_data_device_manager::WlDataDeviceManager>,
    decorations: Option<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1>,
    /// (window tag, mode) of every zxdg_toplevel_decoration_v1 configure, in order.
    pub modes: Vec<(usize, u32)>,
    /// Every wl_data_offer with the kinds it offered, in order of arrival.
    pub offers: Vec<(wl_data_offer::WlDataOffer, Vec<String>)>,
    /// The selections the client's data devices were given, in order.
    pub selections: Vec<Option<wl_data_offer::WlDataOffer>>,
    /// What was asked of the client's data sources: the kind and the pipe to write it into.
    pub sends: Vec<(String, std::os::fd::OwnedFd)>,
    /// (window tag, serial) of every xdg_surface configure, in order.
    pub configures: Vec<(usize, u32)>,
    /// (window tag, width, height, states) of every xdg_toplevel configure, in order.
    pub sizes: Vec<(usize, i32, i32, Vec<u32>)>,
    /// (window tag, entered) of every wl_keyboard enter (true) and leave (false), in order.
    pub keys: Vec<(usize, bool)>,
    /// The last serial acknowledged per window tag.
    acked: std::collections::HashMap<usize, u32>,
}

pub struct Client {
    conn: Connection,
    queue: EventQueue<Seen>,
    pub qh: QueueHandle<Seen>,
    pub seen: Seen,
    /// Asks the server for its state (`run_as`'s probe) and waits for the answer.
    probe: Option<(mpsc::Sender<()>, mpsc::Receiver<String>)>,
}

pub struct Win {
    pub surface: wl_surface::WlSurface,
    pub xdg: xdg_surface::XdgSurface,
    pub top: Option<xdg_toplevel::XdgToplevel>,
    pub popup: Option<xdg_popup::XdgPopup>,
    pub tag: usize,
}

impl Client {
    pub fn new(stream: UnixStream) -> Client {
        let conn = Connection::from_socket(stream).expect("client connection");
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let mut seen = Seen::default();
        queue.roundtrip(&mut seen).expect("registry");
        assert!(seen.compositor.is_some() && seen.shm.is_some() && seen.wm.is_some(), "the globals a window needs");
        queue.roundtrip(&mut seen).expect("the seat's capabilities");
        assert!(seen.keyboard.is_some(), "seat0 has a keyboard");
        Client { conn, queue, qh, seen, probe: None }
    }

    /// Two round trips: the server's turn after the first lays out and configures (as the frame loop does).
    pub fn rt(&mut self) -> Result<(), String> {
        for _ in 0..2 {
            if self.queue.roundtrip(&mut self.seen).is_err() {
                return Err(match self.conn.protocol_error() {
                    Some(e) => format!("{} error {}: {}", e.object_interface, e.code, e.message),
                    None => "the connection ended without a protocol error".into(),
                });
            }
        }
        Ok(())
    }

    pub fn count(&self, tag: usize) -> usize {
        self.seen.configures.iter().filter(|(t, _)| *t == tag).count()
    }

    pub fn last(&self, tag: usize) -> u32 {
        self.seen.configures.iter().rev().find(|(t, _)| *t == tag).map(|(_, s)| *s).expect("a configure for the window")
    }

    /// A data device on the seat and a data source offering `mimes` (the clipboard's two ends).
    pub fn data_device(&self, mimes: &[&str]) -> (wl_data_device::WlDataDevice, wl_data_source::WlDataSource) {
        let m = self.seen.data_manager.as_ref().expect("wl_data_device_manager");
        let dev = m.get_data_device(self.seen.seat.as_ref().expect("wl_seat"), &self.qh, ());
        let src = m.create_data_source(&self.qh, ());
        for t in mimes {
            src.offer(t.to_string());
        }
        (dev, src)
    }

    pub fn xdg_on(&self, surface: &wl_surface::WlSurface, tag: usize) -> xdg_surface::XdgSurface {
        self.seen.wm.as_ref().expect("xdg_wm_base").get_xdg_surface(surface, &self.qh, tag)
    }

    /// A toplevel's role on a new surface and its initial commit.
    pub fn window(&mut self, tag: usize, parent: Option<&Win>) -> Win {
        let surface = self.seen.compositor.as_ref().expect("wl_compositor").create_surface(&self.qh, tag);
        let xdg = self.xdg_on(&surface, tag);
        let top = xdg.get_toplevel(&self.qh, tag);
        top.set_parent(parent.and_then(|p| p.top.as_ref()));
        surface.commit();
        Win { surface, xdg, top: Some(top), popup: None, tag }
    }

    pub fn popup(&mut self, tag: usize, parent: &Win) -> Win {
        self.popup_placed(tag, parent, |pos| {
            pos.set_size(20, 20);
            pos.set_anchor_rect(0, 0, 1, 1);
        })
    }

    /// A `size` popup that hangs right of the point (x, y) of its parent's window geometry, vertically centred on
    /// it (a submenu at the window's right edge hangs out of the window).
    pub fn popup_right_of(&mut self, tag: usize, parent: &Win, (x, y): (i32, i32), size: (i32, i32)) -> Win {
        self.popup_placed(tag, parent, |pos| {
            pos.set_size(size.0, size.1);
            pos.set_anchor_rect(x - 1, y, 1, 1);
            pos.set_anchor(xdg_positioner::Anchor::Right);
            pos.set_gravity(xdg_positioner::Gravity::Right);
        })
    }

    fn popup_placed(&mut self, tag: usize, parent: &Win, place: impl FnOnce(&xdg_positioner::XdgPositioner)) -> Win {
        let surface = self.seen.compositor.as_ref().expect("wl_compositor").create_surface(&self.qh, tag);
        let xdg = self.xdg_on(&surface, tag);
        let pos = self.seen.wm.as_ref().expect("xdg_wm_base").create_positioner(&self.qh, ());
        place(&pos);
        let popup = xdg.get_popup(Some(&parent.xdg), &pos, &self.qh, tag);
        pos.destroy();
        surface.commit();
        Win { surface, xdg, top: None, popup: Some(popup), tag }
    }

    /// Acks the window's last configure when it has not been acknowledged yet, without a commit.
    pub fn ack(&mut self, w: &Win) {
        let s = self.last(w.tag);
        if self.seen.acked.insert(w.tag, s) != Some(s) {
            w.xdg.ack_configure(s);
        }
    }

    /// Acks the window's last configure when it has not been acknowledged yet, and commits.
    pub fn ack_last(&mut self, w: &Win) {
        self.ack(w);
        w.surface.commit();
    }

    /// Acks the window's last configure (when `ack_last` has not yet) and commits a 1x1 buffer: the window is mapped.
    pub fn map(&mut self, w: &Win) {
        self.ack(w);
        self.commit_buffer(w, (1, 1), None);
    }

    /// Commits a `size` buffer and, when given, the window geometry (x, y, w, h) in it, acknowledging nothing.
    pub fn commit_buffer(&mut self, w: &Win, size: (i32, i32), geometry: Option<(i32, i32, i32, i32)>) {
        let fd = crate::page_client::memfd().expect("memfd");
        let len = size.0 * size.1 * 4;
        rustix::fs::ftruncate(&fd, len as u64).expect("the buffer's size");
        let pool = self.seen.shm.as_ref().expect("wl_shm").create_pool(fd.as_fd(), len, &self.qh, ());
        let buffer = pool.create_buffer(0, size.0, size.1, size.0 * 4, wl_shm::Format::Xrgb8888, &self.qh, ());
        pool.destroy();
        if let Some((x, y, gw, gh)) = geometry {
            w.xdg.set_window_geometry(x, y, gw, gh);
        }
        w.surface.attach(Some(&buffer), 0, 0);
        w.surface.damage_buffer(0, 0, size.0, size.1);
        w.surface.commit();
    }

    /// The window's toplevel decoration, asking for `mode` (zxdg_toplevel_decoration_v1: 1 client side, 2 server
    /// side); its configures go into `modes`.
    pub fn decoration(&self, w: &Win, mode: zxdg_toplevel_decoration_v1::Mode) -> zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1 {
        let m = self.seen.decorations.as_ref().expect("zxdg_decoration_manager_v1");
        let d = m.get_toplevel_decoration(w.top.as_ref().expect("a toplevel"), &self.qh, w.tag);
        d.set_mode(mode);
        d
    }

    pub fn close(&mut self, w: Win) {
        if let Some(t) = w.top {
            t.destroy();
        }
        if let Some(p) = w.popup {
            p.destroy();
        }
        w.xdg.destroy();
        w.surface.destroy();
    }

    /// The server's state as `run_as`'s probe tells it, after everything sent so far was handled.
    pub fn ask(&mut self) -> String {
        self.rt().expect("a round trip before asking");
        let (tx, rx) = self.probe.as_ref().expect("run_as gives a probe");
        tx.send(()).expect("the server loop");
        rx.recv().expect("the server's answer")
    }
}

/// `f` as the client on its own thread, bitscomp's App as the server on this one until the client is done.
pub fn run<R: Send + 'static>(f: impl FnOnce(&mut Client) -> R + Send + 'static) -> R {
    run_as(ClientState::default(), |_| {}, |_| String::new(), f)
}

/// `run` with the client connected with `data` as its data (its pid, for the start bookkeeping), the App prepared
/// by `setup` (before the client connects) and `probe` answering the client's `ask` (it may change the App first).
pub fn run_as<R: Send + 'static>(
    data: ClientState,
    setup: impl FnOnce(&mut App),
    mut probe: impl FnMut(&mut App) -> String,
    f: impl FnOnce(&mut Client) -> R + Send + 'static,
) -> R {
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    let mut d = Display::<App>::new().expect("display");
    let mut app = App::new(d.handle(), "wl-test-client".into(), (2560, 1440));
    setup(&mut app);
    d.handle().insert_client(ours, Arc::new(data)).expect("client");
    let (ask_tx, ask_rx) = mpsc::channel();
    let (answer_tx, answer_rx) = mpsc::channel();
    let client = std::thread::spawn(move || {
        let mut c = Client::new(theirs);
        c.probe = Some((ask_tx, answer_rx));
        f(&mut c)
    });
    while !client.is_finished() {
        d.dispatch_clients(&mut app).expect("dispatch");
        if app.layout_dirty {
            app.apply_layout();
        }
        d.flush_clients().expect("flush");
        if ask_rx.try_recv().is_ok() {
            answer_tx.send(probe(&mut app)).expect("the client waits for it");
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    client.join().expect("the client thread")
}

impl Dispatch<wl_registry::WlRegistry, ()> for Seen {
    fn event(st: &mut Self, reg: &wl_registry::WlRegistry, ev: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = ev {
            match interface.as_str() {
                "wl_compositor" => st.compositor = Some(reg.bind(name, version.min(4), qh, ())),
                "wl_shm" => st.shm = Some(reg.bind(name, 1, qh, ())),
                "xdg_wm_base" => st.wm = Some(reg.bind(name, version.min(6), qh, ())),
                "wl_seat" => st.seat = Some(reg.bind(name, version.min(7), qh, ())),
                "wl_data_device_manager" => st.data_manager = Some(reg.bind(name, version.min(3), qh, ())),
                "zxdg_decoration_manager_v1" => st.decorations = Some(reg.bind(name, 1, qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Seen {
    fn event(_: &mut Self, wm: &xdg_wm_base::XdgWmBase, ev: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = ev {
            wm.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, usize> for Seen {
    fn event(st: &mut Self, _: &xdg_surface::XdgSurface, ev: xdg_surface::Event, tag: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = ev {
            st.configures.push((*tag, serial));
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, usize> for Seen {
    fn event(st: &mut Self, _: &xdg_toplevel::XdgToplevel, ev: xdg_toplevel::Event, tag: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_toplevel::Event::Configure { width, height, states } = ev {
            let states = states.chunks_exact(4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]])).collect();
            st.sizes.push((*tag, width, height, states));
        }
    }
}

impl Dispatch<xdg_popup::XdgPopup, usize> for Seen {
    fn event(_: &mut Self, _: &xdg_popup::XdgPopup, _: xdg_popup::Event, _: &usize, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(Seen: ignore wl_compositor::WlCompositor);
delegate_noop!(Seen: ignore wl_shm::WlShm);
delegate_noop!(Seen: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Seen: ignore wl_buffer::WlBuffer);
delegate_noop!(Seen: ignore xdg_positioner::XdgPositioner);
delegate_noop!(Seen: ignore zxdg_decoration_manager_v1::ZxdgDecorationManagerV1);

impl Dispatch<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1, usize> for Seen {
    fn event(st: &mut Self, _: &zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1, ev: zxdg_toplevel_decoration_v1::Event, tag: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let zxdg_toplevel_decoration_v1::Event::Configure { mode } = ev {
            st.modes.push((*tag, u32::from(mode)));
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Seen {
    fn event(st: &mut Self, seat: &wl_seat::WlSeat, ev: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = ev
            && c.contains(wl_seat::Capability::Keyboard)
            && st.keyboard.is_none()
        {
            st.keyboard = Some(seat.get_keyboard(qh, ()));
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Seen {
    fn event(st: &mut Self, _: &wl_keyboard::WlKeyboard, ev: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_keyboard::Event::Enter { surface, .. } => {
                st.keys.push((*surface.data::<usize>().expect("a surface of `window` or `popup`"), true));
            }
            // A leave sent before the server saw this client destroy the surface names a dead one, without its tag.
            wl_keyboard::Event::Leave { surface, .. } if surface.is_alive() => {
                st.keys.push((*surface.data::<usize>().expect("a surface of `window` or `popup`"), false));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_surface::WlSurface, usize> for Seen {
    fn event(_: &mut Self, _: &wl_surface::WlSurface, _: wl_surface::Event, _: &usize, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(Seen: ignore wl_data_device_manager::WlDataDeviceManager);

impl Dispatch<wl_data_device::WlDataDevice, ()> for Seen {
    fn event(st: &mut Self, _: &wl_data_device::WlDataDevice, ev: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_data_device::Event::DataOffer { id } => st.offers.push((id, Vec::new())),
            wl_data_device::Event::Selection { id } => st.selections.push(id),
            _ => {}
        }
    }

    wayland_client::event_created_child!(Seen, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for Seen {
    fn event(st: &mut Self, offer: &wl_data_offer::WlDataOffer, ev: wl_data_offer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_data_offer::Event::Offer { mime_type } = ev
            && let Some((_, kinds)) = st.offers.iter_mut().find(|(o, _)| o == offer)
        {
            kinds.push(mime_type);
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, ()> for Seen {
    fn event(st: &mut Self, _: &wl_data_source::WlDataSource, ev: wl_data_source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_data_source::Event::Send { mime_type, fd } = ev {
            st.sends.push((mime_type, fd));
        }
    }
}

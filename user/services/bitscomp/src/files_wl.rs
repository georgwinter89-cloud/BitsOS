//! Wave 60: the file view process's Wayland side: its window (page_client's 1x1 toplevel, stretched by
//! wp_viewporter; bitscomp draws the content), and the input a program gets: the pointer (wl_pointer, the cursor
//! by wp_cursor_shape), the keys (wl_keyboard with its xkb keymap, the key repeat the compositor names) and the
//! clipboard (wl_data_device: files and text offered, read back for a paste). Events become `In` for the view;
//! nothing here waits.

use std::io::PipeReader;
use std::os::fd::AsFd;
use std::time::Duration;

use smithay::input::keyboard::{Keysym, xkb};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::cursor_shape::v1::client::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

use crate::files_input::Mods;

/// An offer of the clipboard and the types it names.
type Offer = (wl_data_offer::WlDataOffer, Vec<String>);
/// What this window puts on the clipboard: its source and each type's bytes.
type Source = (wl_data_source::WlDataSource, Vec<(String, Vec<u8>)>);

/// What the view gets from the seat and the window.
#[derive(Clone, Debug, PartialEq)]
pub enum In {
    Size(i32, i32),
    Motion(f64, f64),
    Leave,
    Button { button: u32, pressed: bool, time: Duration },
    /// Wheel notches (positive: down).
    Wheel(f64),
    Key { sym: Keysym, text: String, time: Duration },
    /// The keyboard left the window.
    Unfocused,
    Close,
    /// The clipboard's offer changed: whether it holds files.
    Offer(bool),
    /// What this window offered is no longer the clipboard.
    ClipGone,
}

#[derive(Default)]
pub struct Wl {
    /// The window takes input (the file view): only then the seat, the clipboard and the cursor shapes are bound;
    /// a page bitscomp draws and drives itself binds what it did before them.
    pub input: bool,
    /// What follows the folder in the window's title: the look's program name (`Bilder – Datei-Explorer`,
    /// `Bilder · Dateien`).
    pub title_tail: &'static str,
    pub compositor: Option<wl_compositor::WlCompositor>,
    pub shm: Option<wl_shm::WlShm>,
    pub wm: Option<xdg_wm_base::XdgWmBase>,
    pub viewporter: Option<wp_viewporter::WpViewporter>,
    pub seat: Option<wl_seat::WlSeat>,
    pub ddm: Option<wl_data_device_manager::WlDataDeviceManager>,
    pub shapes: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    pub surface: Option<wl_surface::WlSurface>,
    pub viewport: Option<wp_viewport::WpViewport>,
    pub xdg: Option<xdg_surface::XdgSurface>,
    pub top: Option<xdg_toplevel::XdgToplevel>,
    buffer: Option<wl_buffer::WlBuffer>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    device: Option<wl_data_device::WlDataDevice>,
    shape: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    xkb: Option<(xkb::Keymap, xkb::State)>,
    /// The key repeat (rate per second, delay) the compositor names.
    pub repeat: (i32, i32),
    asked: (i32, i32),
    /// The serial of the last input event (a clipboard set needs one).
    pub serial: u32,
    enter_serial: u32,
    /// The clipboard's offer and its types.
    offer: Option<Offer>,
    offers: Vec<Offer>,
    /// What this window offers now, by type.
    pub source: Option<Source>,
    pub events: Vec<In>,
    pub mods: Mods,
    /// A pressed key that repeats: its code.
    pub held: Option<u32>,
    /// What went wrong that the view says in a line (the keymap, the clipboard).
    pub failed: Option<String>,
    /// What ends the window (no buffer).
    pub fatal: Option<String>,
}

impl Wl {
    fn map(&mut self, qh: &QueueHandle<Wl>) -> std::io::Result<()> {
        let fd = crate::page_client::memfd()?;
        let shm = self.shm.as_ref().ok_or_else(|| std::io::Error::other("no wl_shm"))?;
        let pool = shm.create_pool(fd.as_fd(), 4, qh, ());
        let buffer = pool.create_buffer(0, 1, 1, 4, wl_shm::Format::Xrgb8888, qh, ());
        pool.destroy();
        let s = self.surface.as_ref().ok_or_else(|| std::io::Error::other("no surface"))?;
        s.attach(Some(&buffer), 0, 0);
        s.damage_buffer(0, 0, 1, 1);
        self.buffer = Some(buffer);
        Ok(())
    }

    pub fn set_title(&self, t: &str) {
        if let Some(top) = &self.top {
            top.set_title(format!("{t}{}", self.title_tail));
        }
    }

    /// Puts `types` (each with its bytes) on the clipboard.
    pub fn offer(&mut self, types: Vec<(String, Vec<u8>)>, qh: &QueueHandle<Wl>) {
        let (Some(ddm), Some(dev)) = (&self.ddm, &self.device) else {
            self.failed = Some("Die Zwischenablage gibt es hier nicht (kein wl_data_device_manager).".into());
            return;
        };
        let src = ddm.create_data_source(qh, ());
        for (t, _) in &types {
            src.offer(t.clone());
        }
        dev.set_selection(Some(&src), self.serial);
        if let Some((old, _)) = self.source.replace((src, types)) {
            old.destroy();
        }
    }

    /// The clipboard emptied (after cut files were moved).
    pub fn clear_selection(&mut self) {
        if let Some(dev) = &self.device {
            dev.set_selection(None, self.serial);
        }
        if let Some((old, _)) = self.source.take() {
            old.destroy();
        }
    }

    /// The clipboard's bytes of the first of `types` it offers, through a pipe read on a thread of its own (the
    /// program that offers them may be slow); None when it offers none of them.
    pub fn receive(&self, types: &[&str]) -> Result<Option<(String, PipeReader)>, String> {
        let Some((offer, offered)) = self.offer.as_ref() else { return Ok(None) };
        let Some(t) = types.iter().find(|t| offered.iter().any(|o| o == *t)) else { return Ok(None) };
        let (r, w) = std::io::pipe().map_err(|e| format!("Die Zwischenablage ließ sich nicht lesen: {e}"))?;
        offer.receive(t.to_string(), w.as_fd());
        drop(w);
        Ok(Some((t.to_string(), r)))
    }

    pub fn offered(&self) -> Vec<String> {
        self.offer.as_ref().map(|(_, t)| t.clone()).unwrap_or_default()
    }

    fn size(&self) {
        let (w, h) = self.asked;
        if w <= 0 || h <= 0 {
            return;
        }
        if let Some(v) = &self.viewport {
            v.set_destination(w, h);
        }
        if let Some(x) = &self.xdg {
            x.set_window_geometry(0, 0, w, h);
        }
    }

    /// Key `code` (evdev, as wl_keyboard names it) at event time `time`, by the keymap and its state now.
    fn key_event(&mut self, code: u32, time: Duration) {
        let Some((_, st)) = &self.xkb else { return };
        let k = xkb::Keycode::new(code + 8);
        let (sym, text) = (st.key_get_one_sym(k), st.key_get_utf8(k));
        self.events.push(In::Key { sym, text, time });
    }

    /// The key held repeats (called by the loop at the repeat rate).
    pub fn repeat_key(&mut self, time: Duration) {
        if let Some(code) = self.held {
            self.key_event(code, time);
        }
    }

    fn repeats(&self, code: u32) -> bool {
        self.xkb.as_ref().is_some_and(|(km, _)| km.key_repeats(xkb::Keycode::new(code + 8)))
    }

    fn cursor(&self) {
        if let Some(s) = &self.shape {
            s.set_shape(self.enter_serial, wp_cursor_shape_device_v1::Shape::Default);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Wl {
    fn event(st: &mut Self, reg: &wl_registry::WlRegistry, ev: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = ev {
            match interface.as_str() {
                "wl_compositor" => st.compositor = Some(reg.bind(name, version.min(4), qh, ())),
                "wl_shm" => st.shm = Some(reg.bind(name, 1, qh, ())),
                "xdg_wm_base" => st.wm = Some(reg.bind(name, version.min(2), qh, ())),
                "wp_viewporter" => st.viewporter = Some(reg.bind(name, 1, qh, ())),
                "wl_seat" if st.input => st.seat = Some(reg.bind(name, version.min(8), qh, ())),
                "wl_data_device_manager" if st.input => st.ddm = Some(reg.bind(name, version.min(3), qh, ())),
                "wp_cursor_shape_manager_v1" if st.input => st.shapes = Some(reg.bind(name, 1, qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Wl {
    fn event(st: &mut Self, seat: &wl_seat::WlSeat, ev: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = ev {
            if c.contains(wl_seat::Capability::Pointer) && st.pointer.is_none() {
                let p = seat.get_pointer(qh, ());
                st.shape = st.shapes.as_ref().map(|m| m.get_pointer(&p, qh, ()));
                st.pointer = Some(p);
            }
            if c.contains(wl_seat::Capability::Keyboard) && st.keyboard.is_none() {
                st.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if st.device.is_none()
                && let Some(ddm) = &st.ddm
            {
                st.device = Some(ddm.get_data_device(seat, qh, ()));
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Wl {
    fn event(st: &mut Self, _: &wl_pointer::WlPointer, ev: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_pointer::Event::Enter { serial, surface_x, surface_y, .. } => {
                st.enter_serial = serial;
                st.cursor();
                st.events.push(In::Motion(surface_x, surface_y));
            }
            wl_pointer::Event::Leave { .. } => st.events.push(In::Leave),
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => st.events.push(In::Motion(surface_x, surface_y)),
            wl_pointer::Event::Button { serial, time, button, state } => {
                st.serial = serial;
                let pressed = state == WEnum::Value(wl_pointer::ButtonState::Pressed);
                st.events.push(In::Button { button, pressed, time: Duration::from_millis(time as u64) });
            }
            wl_pointer::Event::AxisValue120 { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), value120 } => {
                st.events.push(In::Wheel(value120 as f64 / 120.0));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Wl {
    fn event(st: &mut Self, _: &wl_keyboard::WlKeyboard, ev: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
                // SAFETY: the compositor's keymap fd, of `size` bytes as it says; xkbcommon maps it read-only and
                // private (wl_keyboard version 7 and later) and copies what it needs.
                match unsafe { xkb::Keymap::new_from_fd(&ctx, fd, size as usize, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS) } {
                    Ok(Some(km)) => {
                        let state = xkb::State::new(&km);
                        st.xkb = Some((km, state));
                    }
                    Ok(None) => st.failed = Some("Die Tastaturbelegung des Desktops ließ sich nicht lesen.".into()),
                    Err(e) => st.failed = Some(format!("Die Tastaturbelegung des Desktops ließ sich nicht lesen: {e}")),
                }
            }
            wl_keyboard::Event::Leave { .. } => {
                st.held = None;
                st.events.push(In::Unfocused);
            }
            wl_keyboard::Event::Key { serial, time, key, state } => {
                st.serial = serial;
                if state == WEnum::Value(wl_keyboard::KeyState::Pressed) {
                    st.key_event(key, Duration::from_millis(time as u64));
                    st.held = st.repeats(key).then_some(key);
                } else if st.held == Some(key) {
                    st.held = None;
                }
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                if let Some((_, s)) = &mut st.xkb {
                    s.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                    let on = |n: &str| s.mod_name_is_active(n, xkb::STATE_MODS_EFFECTIVE);
                    st.mods = Mods { ctrl: on(xkb::MOD_NAME_CTRL), shift: on(xkb::MOD_NAME_SHIFT), alt: on(xkb::MOD_NAME_ALT), logo: on(xkb::MOD_NAME_LOGO) };
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => st.repeat = (rate, delay),
            _ => {}
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for Wl {
    fn event(st: &mut Self, _: &wl_data_device::WlDataDevice, ev: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_data_device::Event::DataOffer { id } => st.offers.push((id, Vec::new())),
            wl_data_device::Event::Selection { id } => {
                let found = id.as_ref().and_then(|o| st.offers.iter().position(|(x, _)| x == o)).map(|i| st.offers.remove(i));
                if let Some((old, _)) = std::mem::replace(&mut st.offer, found) {
                    old.destroy();
                }
                for (o, _) in st.offers.drain(..) {
                    o.destroy();
                }
                let files = crate::files_clip::files_type(&st.offered()).is_some();
                st.events.push(In::Offer(files));
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(Wl, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for Wl {
    fn event(st: &mut Self, o: &wl_data_offer::WlDataOffer, ev: wl_data_offer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_data_offer::Event::Offer { mime_type } = ev
            && let Some((_, types)) = st.offers.iter_mut().find(|(x, _)| x == o)
        {
            types.push(mime_type);
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, ()> for Wl {
    fn event(st: &mut Self, src: &wl_data_source::WlDataSource, ev: wl_data_source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_data_source::Event::Send { mime_type, fd } => {
                let bytes = st.source.as_ref().filter(|(s, _)| s == src).and_then(|(_, t)| t.iter().find(|(m, _)| *m == mime_type)).map(|(_, b)| b.clone());
                if let Some(b) = bytes {
                    // A reader that is slow must not stop the view: the bytes go out on a thread of their own.
                    crate::clip_read::hand_over(fd, b);
                }
            }
            wl_data_source::Event::Cancelled => {
                if st.source.as_ref().is_some_and(|(s, _)| s == src) {
                    st.source = None;
                    st.events.push(In::ClipGone);
                }
                src.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Wl {
    fn event(_: &mut Self, wm: &xdg_wm_base::XdgWmBase, ev: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = ev {
            wm.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for Wl {
    fn event(st: &mut Self, x: &xdg_surface::XdgSurface, ev: xdg_surface::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = ev {
            x.ack_configure(serial);
            if st.buffer.is_none()
                && let Err(e) = st.map(qh)
            {
                st.fatal = Some(format!("buffer: {e}"));
                return;
            }
            st.size();
            if let Some(s) = &st.surface {
                s.commit();
            }
            if st.asked.0 > 0 && st.asked.1 > 0 {
                st.events.push(In::Size(st.asked.0, st.asked.1));
            }
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Wl {
    fn event(st: &mut Self, _: &xdg_toplevel::XdgToplevel, ev: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            xdg_toplevel::Event::Close => st.events.push(In::Close),
            xdg_toplevel::Event::Configure { width, height, .. } if width > 0 && height > 0 => st.asked = (width, height),
            _ => {}
        }
    }
}

delegate_noop!(Wl: ignore wl_compositor::WlCompositor);
delegate_noop!(Wl: ignore wl_surface::WlSurface);
delegate_noop!(Wl: ignore wl_shm::WlShm);
delegate_noop!(Wl: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Wl: ignore wl_buffer::WlBuffer);
delegate_noop!(Wl: ignore wp_viewporter::WpViewporter);
delegate_noop!(Wl: ignore wp_viewport::WpViewport);
delegate_noop!(Wl: ignore wl_data_device_manager::WlDataDeviceManager);
delegate_noop!(Wl: ignore wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
delegate_noop!(Wl: ignore wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);

#[cfg(test)]
#[path = "files_wl_tests.rs"]
mod tests;

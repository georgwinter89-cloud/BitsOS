//! Wave 62 (PB): xdg-foreign's exporter, v2 and v1, only as far as a file dialog's parent needs it. A program
//! (Brave, GTK) exports its toplevel and passes `wayland:<handle>` to the portal as the dialog's parent; bitscomp
//! finds the window behind the handle (`Foreign::surface_of`, portal_link). The importer is not offered: the
//! dialog is bitscomp's own window, no program imports a surface of another. Smithay's xdg_foreign keeps its
//! handle table private, so the table is bitscomp's. A handle is unguessable (128 random bits) and goes with its
//! exported object or its surface.

use std::collections::HashMap;

use smithay::reexports::wayland_protocols::xdg::foreign::zv1::server::zxdg_exported_v1::{self as exported1, ZxdgExportedV1};
use smithay::reexports::wayland_protocols::xdg::foreign::zv1::server::zxdg_exporter_v1::{self as exporter1, ZxdgExporterV1};
use smithay::reexports::wayland_protocols::xdg::foreign::zv2::server::zxdg_exported_v2::{self as exported2, ZxdgExportedV2};
use smithay::reexports::wayland_protocols::xdg::foreign::zv2::server::zxdg_exporter_v2::{self as exporter2, ZxdgExporterV2};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use crate::state::App;

/// The exported toplevels by handle.
#[derive(Default)]
pub struct Foreign {
    handles: HashMap<String, WlSurface>,
}

pub fn global(dh: &DisplayHandle) {
    dh.create_global::<App, ZxdgExporterV2, ()>(1, ());
    dh.create_global::<App, ZxdgExporterV1, ()>(1, ());
}

/// 128 bits of the kernel's randomness as 32 hex digits.
fn token() -> Result<String, String> {
    let mut b = [0u8; 16];
    match usys::getrandom(&mut b, 0) {
        Ok(16) => Ok(b.iter().map(|x| format!("{x:02x}")).collect()),
        Ok(n) => Err(format!("getrandom gave {n} of 16 bytes")),
        Err(e) => Err(format!("getrandom: {e}")),
    }
}

impl Foreign {
    /// A new handle for `surface`; Err when the kernel gives no random number.
    fn export(&mut self, surface: WlSurface) -> Result<String, String> {
        let mut t = token()?;
        while self.handles.contains_key(&t) {
            t = token()?;
        }
        self.handles.retain(|_, s| s.is_alive());
        self.handles.insert(t.clone(), surface);
        Ok(t)
    }

    fn unexport(&mut self, handle: &str) {
        self.handles.remove(handle);
    }

    /// The live surface a handle names.
    pub fn surface_of(&self, handle: &str) -> Option<&WlSurface> {
        self.handles.get(handle).filter(|s| s.is_alive())
    }
}

/// The handle for an export. Without the kernel's randomness no unguessable handle can be made: the export then
/// gets no handle event (the protocols have no error for it, and nothing else of the program is touched) and the
/// journal says why.
fn handle_for(app: &mut App, surface: WlSurface) -> Option<String> {
    match app.foreign.export(surface) {
        Ok(h) => Some(h),
        Err(why) => {
            crate::report::warn("foreign.no_handle", &format!("why={}", svcevents::q(&why)));
            None
        }
    }
}

impl GlobalDispatch<ZxdgExporterV2, ()> for App {
    fn bind(_: &mut App, _: &DisplayHandle, _: &Client, res: New<ZxdgExporterV2>, _: &(), init: &mut DataInit<'_, App>) {
        init.init(res, ());
    }
}

impl Dispatch<ZxdgExporterV2, ()> for App {
    fn request(app: &mut App, _: &Client, res: &ZxdgExporterV2, req: exporter2::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, App>) {
        if let exporter2::Request::ExportToplevel { id, surface } = req {
            if smithay::wayland::compositor::get_role(&surface) != Some(smithay::wayland::shell::xdg::XDG_TOPLEVEL_ROLE) {
                res.post_error(exporter2::Error::InvalidSurface, "the surface is no xdg_toplevel");
                return;
            }
            match handle_for(app, surface) {
                Some(h) => init.init(id, h.clone()).handle(h),
                // No handle: the object still needs its data (wayland-server panics without); "" names no export.
                None => drop(init.init(id, String::new())),
            }
        }
    }
}

impl Dispatch<ZxdgExportedV2, String> for App {
    fn request(_: &mut App, _: &Client, _: &ZxdgExportedV2, _: exported2::Request, _: &String, _: &DisplayHandle, _: &mut DataInit<'_, App>) {}

    fn destroyed(app: &mut App, _: ClientId, _: &ZxdgExportedV2, handle: &String) {
        app.foreign.unexport(handle);
    }
}

impl GlobalDispatch<ZxdgExporterV1, ()> for App {
    fn bind(_: &mut App, _: &DisplayHandle, _: &Client, res: New<ZxdgExporterV1>, _: &(), init: &mut DataInit<'_, App>) {
        init.init(res, ());
    }
}

/// v1 has no error for a surface that is no toplevel: it gets a handle that names no window.
impl Dispatch<ZxdgExporterV1, ()> for App {
    fn request(app: &mut App, _: &Client, _: &ZxdgExporterV1, req: exporter1::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, App>) {
        if let exporter1::Request::Export { id, surface } = req {
            match handle_for(app, surface) {
                Some(h) => init.init(id, h.clone()).handle(h),
                // No handle: the object still needs its data (wayland-server panics without); "" names no export.
                None => drop(init.init(id, String::new())),
            }
        }
    }
}

impl Dispatch<ZxdgExportedV1, String> for App {
    fn request(_: &mut App, _: &Client, _: &ZxdgExportedV1, _: exported1::Request, _: &String, _: &DisplayHandle, _: &mut DataInit<'_, App>) {}

    fn destroyed(app: &mut App, _: ClientId, _: &ZxdgExportedV1, handle: &String) {
        app.foreign.unexport(handle);
    }
}

#[cfg(test)]
#[path = "xdg_foreign_tests.rs"]
pub(crate) mod tests;

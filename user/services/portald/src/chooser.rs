//! org.freedesktop.portal.FileChooser at /org/freedesktop/portal/desktop: OpenFile, SaveFile and SaveFiles, version
//! 4 as xdg-desktop-portal 1.20 has it. Each answers at once with its Request's path; the dialog's answer comes
//! later as that Request's Response, never before the reply went out.

use crate::wire::Method;
use std::collections::HashMap;
use std::sync::Arc;
use zbus::message::Header;
use zbus::object_server::ResponseDispatchNotifier;
use zbus::{Connection, DBusError, OwnedObjectPath, OwnedVariant, interface};

pub const PATH: &str = "/org/freedesktop/portal/desktop";
/// file-chooser.c:887 of 1.20.0.
pub const VERSION: u32 = 4;

/// The portal's errors, with the names xdg-desktop-portal gives them.
#[derive(Debug, DBusError)]
#[zbus(prefix = "org.freedesktop.portal.Error")]
pub enum PortalError {
    #[zbus(error)]
    ZBus(zbus::Error),
    InvalidArgument(String),
    NotAllowed(String),
    Failed(String),
}

pub type Handle = ResponseDispatchNotifier<OwnedObjectPath>;

pub struct FileChooser {
    pub portal: Arc<crate::serve::Portal>,
}

#[interface(name = "org.freedesktop.portal.FileChooser")]
impl FileChooser {
    async fn open_file(
        &self,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        parent_window: String,
        title: String,
        options: HashMap<String, OwnedVariant>,
    ) -> Result<Handle, PortalError> {
        self.portal.start(conn, &hdr, Method::OpenFile, &parent_window, &title, &options).await
    }

    async fn save_file(
        &self,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        parent_window: String,
        title: String,
        options: HashMap<String, OwnedVariant>,
    ) -> Result<Handle, PortalError> {
        self.portal.start(conn, &hdr, Method::SaveFile, &parent_window, &title, &options).await
    }

    async fn save_files(
        &self,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        parent_window: String,
        title: String,
        options: HashMap<String, OwnedVariant>,
    ) -> Result<Handle, PortalError> {
        self.portal.start(conn, &hdr, Method::SaveFiles, &parent_window, &title, &options).await
    }

    /// The portal's name for it is lower case (zbus would say "Version").
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        VERSION
    }
}

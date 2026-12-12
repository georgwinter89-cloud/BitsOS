//! The Request objects (org.freedesktop.portal.Request): one per open dialog at
//! `/org/freedesktop/portal/desktop/request/<sender>/<token>`, as xdg-desktop-portal 1.20 names them (the sender
//! without ':' and with '.' as '_', the token `handle_token` or "t"; a path in use gets a random number
//! appended, as xdp-request.c does with g_random_int). `Close` is the creating sender's alone; it ends the dialog and no Response follows.

use std::collections::HashMap;
use std::sync::Mutex;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::{Connection, Variant, fdo, interface};
use zruntime::{Shared, Task};

pub const PREFIX: &str = "/org/freedesktop/portal/desktop/request";

/// An open request: who made it and the task that waits for the dialog (None until it is spawned).
pub struct Live {
    pub sender: String,
    pub task: Option<Task<(), Shared>>,
}

#[derive(Default)]
pub struct Requests {
    map: Mutex<HashMap<String, Live>>,
}

fn random_u32() -> Result<u32, String> {
    let mut b = [0u8; 4];
    match usys::getrandom(&mut b, 0) {
        Ok(4) => Ok(u32::from_ne_bytes(b)),
        Ok(n) => Err(format!("getrandom gave {n} of 4 bytes")),
        Err(e) => Err(format!("getrandom: {e}")),
    }
}

/// The sender's part of a request path.
pub fn sender_part(sender: &str) -> String {
    sender.trim_start_matches(':').replace('.', "_")
}

impl Requests {
    /// A free path for `sender`'s request, taken at once; Err when the kernel gives no random number.
    pub fn reserve(&self, sender: &str, token: Option<&str>) -> Result<String, String> {
        let base = format!("{PREFIX}/{}/{}", sender_part(sender), token.unwrap_or("t"));
        let mut m = crate::lock(&self.map);
        let mut path = base.clone();
        while m.contains_key(&path) {
            path = format!("{base}/{}", random_u32()?);
        }
        m.insert(path.clone(), Live { sender: sender.to_string(), task: None });
        Ok(path)
    }

    /// The task waiting for the request's dialog; one that finished already is let go.
    pub fn set_task(&self, path: &str, task: Task<(), Shared>) {
        match crate::lock(&self.map).get_mut(path) {
            Some(l) => l.task = Some(task),
            None => task.detach(),
        }
    }

    /// Ends the request at `path`: Some when it was open (only the first of its ends gets it).
    pub fn take(&self, path: &str) -> Option<Live> {
        crate::lock(&self.map).remove(path)
    }

    pub fn sender_of(&self, path: &str) -> Option<String> {
        crate::lock(&self.map).get(path).map(|l| l.sender.clone())
    }

    /// Ends every request of `sender` (it left the bus).
    pub fn take_sender(&self, sender: &str) -> Vec<(String, Live)> {
        let mut m = crate::lock(&self.map);
        let paths: Vec<String> = m.iter().filter(|(_, l)| l.sender == sender).map(|(p, _)| p.clone()).collect();
        paths.into_iter().filter_map(|p| m.remove(&p).map(|l| (p, l))).collect()
    }
}

/// One Request object on the bus.
pub struct Request {
    pub path: String,
    pub portal: std::sync::Arc<crate::serve::Portal>,
}

#[interface(name = "org.freedesktop.portal.Request")]
impl Request {
    async fn close(&self, #[zbus(header)] hdr: Header<'_>, #[zbus(connection)] conn: &Connection) -> fdo::Result<()> {
        let caller = hdr.sender().map(|s| s.to_string());
        match self.portal.reqs.sender_of(&self.path) {
            Some(owner) if Some(&owner) != caller.as_ref() => Err(fdo::Error::AccessDenied("Portal operation not allowed: Unmatched caller".into())),
            Some(_) => {
                self.portal.close(conn, &self.path, "Close").await;
                Ok(())
            }
            // Ended meanwhile (answered or closed): nothing is open any more.
            None => Ok(()),
        }
    }

    /// Sent to the request's sender only, as 1.20 does.
    #[zbus(signal)]
    pub async fn response(emitter: &SignalEmitter<'_>, response: u32, results: HashMap<&str, Variant<'_>>) -> zbus::Result<()>;
}

//! `portald serve`: the person's session bus with the portal on it (`--bus PATH`, the default), or the portal on a
//! bus that is there already (`--on ADDRESS`: Steam's own dbus-daemon, which Steam's tools need). Each request goes
//! to the dialog (desk.rs) in a task of its own; its answer, a Close or the caller leaving the bus ends it.

use crate::chooser::{FileChooser, Handle, PortalError};
use crate::request::{Request, Requests};
use crate::wire::{self, Answer, Caller, Method};
use futures_util::StreamExt;
use futures_util::future::{Either, select};
use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use svcevents::{Events, Level, q};
use zbus::fdo::DBusProxy;
use zbus::message::Header;
use zbus::names::BusName;
use zbus::object_server::{ResponseDispatchNotifier, SignalEmitter};
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Variant};

/// Where the portal is served.
pub enum Place {
    /// portald's own bus at this socket.
    Own(PathBuf),
    /// A bus that runs already.
    On(String),
}

pub struct Opts {
    pub place: Place,
    /// bitscomp's dialog socket.
    pub desk: PathBuf,
    pub ev: Events,
}

pub struct Portal {
    pub desk: PathBuf,
    /// The person's uid: portald's own.
    pub uid: u32,
    pub reqs: Requests,
    next: AtomicU64,
    pub ev: Events,
}

pub fn run(o: Opts) -> Result<(), String> {
    zruntime::block_on(serve(o))
}

async fn serve(o: Opts) -> Result<(), String> {
    let portal = Arc::new(Portal {
        desk: o.desk,
        uid: rustix::process::getuid().as_raw(),
        reqs: Requests::default(),
        next: AtomicU64::new(1),
        ev: o.ev,
    });
    match o.place {
        Place::On(addr) => up(portal, &addr, || Ok(())).await,
        Place::Own(path) => {
            let crate::bus::Own { mut bus, temp, path } = crate::bus::Own::bind(&path).await?;
            let addr = format!("unix:path={}", temp.display());
            let ev = portal.ev.clone();
            let r = {
                let running = pin!(bus.run());
                let served = pin!(up(portal, &addr, || crate::bus::publish(&temp, &path)));
                match select(running, served).await {
                    Either::Left((r, _)) => r.map_err(|e| format!("the bus stopped: {e}")),
                    Either::Right((r, _)) => r,
                }
            };
            for p in [&temp, &path] {
                svcevents::sockfile::remove(&ev, p);
            }
            r
        }
    }
}

/// Owns the portal's name on the bus at `addr`, puts the bus in place (`publish`) and serves until the bus ends.
async fn up(portal: Arc<Portal>, addr: &str, publish: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let conn = zbus::connection::Builder::address(addr)
        .name(crate::policy::NAME)
        // zbus's default lets a later RequestName with REPLACE_EXISTING take the name: never here.
        .allow_name_replacements(false)
        .replace_existing_names(false)
        .serve_at(crate::chooser::PATH, FileChooser { portal: portal.clone() })
        .build()
        .await
        .map_err(|e| format!("the portal on {addr}: {e}"))?;
    let dbus = DBusProxy::new(&conn).await.map_err(|e| format!("the bus's own interface: {e}"))?;
    let mut gone = dbus.receive_name_owner_changed().await.map_err(|e| format!("watching who leaves the bus: {e}"))?;
    publish()?;
    let name = conn.unique_name().expect("a bus connection has a unique name").to_string();
    portal.ev.emit(Level::Info, "bus.running", &format!("address={} name={}", q(addr), q(&name)));
    while let Some(sig) = gone.next().await {
        match sig.args() {
            Ok(a) if a.new_owner.is_none() && a.name.starts_with(':') => portal.left(&conn, a.name.as_str()).await,
            Ok(_) => {}
            Err(e) => portal.ev.emit(Level::Warn, "bus.signal_unread", &format!("error={}", q(&e.to_string()))),
        }
    }
    Err("the bus ended its signals: it is gone".into())
}

/// Only the person's programs may ask. busd lets no other uid connect; a foreign bus (`serve --on`) might.
fn allowed(caller: u32, own: u32) -> Result<(), PortalError> {
    if caller == own {
        return Ok(());
    }
    Err(PortalError::NotAllowed(format!("Portal operation not allowed: uid {caller} is not the person's")))
}

impl Portal {
    /// One FileChooser call: checked, its Request exported, the dialog asked once the reply has gone out.
    pub async fn start(
        self: &Arc<Self>,
        conn: &Connection,
        hdr: &Header<'_>,
        m: Method,
        parent: &str,
        title: &str,
        options: &HashMap<String, OwnedVariant>,
    ) -> Result<Handle, PortalError> {
        let sender = hdr.sender().ok_or_else(|| PortalError::Failed("the call names no sender".into()))?.to_string();
        let caller = self.caller(conn, &sender).await?;
        allowed(caller.uid, self.uid)?;
        let checked = crate::options::check(m, options).map_err(|crate::options::Invalid(e)| PortalError::InvalidArgument(e))?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let path = self.reqs.reserve(&sender, checked.token.as_deref()).map_err(|e| PortalError::Failed(format!("a request path: {e}")))?;
        let object = Request { path: path.clone(), portal: self.clone() };
        if let Err(e) = conn.object_server().at(path.as_str(), object).await {
            self.reqs.take(&path);
            return Err(PortalError::Failed(format!("exporting {path}: {e}")));
        }
        let handle = OwnedObjectPath::try_from(path.clone()).map_err(|e| PortalError::Failed(format!("{path}: {e}")))?;
        let line = wire::request(id, m, &caller, parent, title, checked.line);
        self.ev.emit(Level::Info, "request", &format!("id={id} method={} pid={} path={}", m.dbus(), caller.pid, q(&path)));
        let (reply, sent) = ResponseDispatchNotifier::new(handle);
        let (me, conn2, path2) = (self.clone(), conn.clone(), path.clone());
        let task = zruntime::spawn(async move {
            sent.await;
            let answer = crate::desk::ask(&me.desk, &line).await;
            me.finish(&conn2, &path2, answer).await;
        });
        self.reqs.set_task(&path, task);
        Ok(reply)
    }

    async fn caller(&self, conn: &Connection, sender: &str) -> Result<Caller, PortalError> {
        let dbus = DBusProxy::new(conn).await?;
        let name = BusName::try_from(sender).map_err(|e| PortalError::Failed(format!("{sender}: {e}")))?;
        let uid = dbus.get_connection_unix_user(name.clone()).await.map_err(|e| PortalError::Failed(format!("who is {sender}: {e}")))?;
        let pid = dbus.get_connection_unix_process_id(name).await.map_err(|e| PortalError::Failed(format!("which process is {sender}: {e}")))?;
        Ok(Caller { pid, uid, sender: sender.to_string() })
    }

    /// The dialog answered (or could not): the Response to the request's sender, then the object goes.
    async fn finish(&self, conn: &Connection, path: &str, answer: Answer) {
        // Closed meanwhile: no Response (the portal's rule for Close).
        let Some(live) = self.reqs.take(path) else { return };
        if let Some(t) = live.task {
            t.detach();
        }
        let (code, uris, choices, filter) = match answer {
            // bitscomp builds every URI from a path: another kind is its fault, and a list without it would hide that
            // (and shift SaveFiles' names against their files). A declared difference: 1.20 drops such a URI and
            // answers 0 with the rest, for host programs too (plan/spec/programs.md section 8).
            Answer::Chosen { uris, choices, current_filter } => match uris.iter().position(|u| !u.starts_with("file://")) {
                Some(i) => {
                    self.ev.emit(Level::Warn, "answer.not_file", &format!("path={} uri={}", q(path), q(&uris[i])));
                    (2, Vec::new(), None, None)
                }
                None => (0u32, uris, choices, current_filter),
            },
            Answer::Cancelled => (1, Vec::new(), None, None),
            Answer::Ended(why) => {
                self.ev.emit(Level::Warn, "answer.ended", &format!("path={} reason={}", q(path), q(&why)));
                (2, Vec::new(), None, None)
            }
        };
        let mut results: HashMap<&str, Variant<'_>> = HashMap::new();
        results.insert("uris", Variant::from(uris));
        if let Some(c) = choices {
            results.insert("choices", Variant::from(c));
        }
        if let Some(f) = filter {
            results.insert("current_filter", Variant::from(f));
        }
        let sent = match (SignalEmitter::new(conn, path), BusName::try_from(live.sender.as_str())) {
            (Ok(e), Ok(to)) => Request::response(&e.set_destination(to), code, results).await,
            (Err(e), _) | (_, Err(e)) => Err(e),
        };
        if let Err(e) = sent {
            self.ev.emit(Level::Warn, "response.unsent", &format!("path={} error={}", q(path), q(&e.to_string())));
        }
        self.unexport(conn, path).await;
    }

    /// The request ends without a Response (Close, or its sender left): its dialog is dropped.
    pub async fn close(&self, conn: &Connection, path: &str, why: &str) {
        let Some(live) = self.reqs.take(path) else { return };
        if let Some(t) = live.task {
            t.cancel().await;
        }
        self.ev.emit(Level::Info, "request.closed", &format!("path={} by={why}", q(path)));
        self.unexport(conn, path).await;
    }

    async fn left(&self, conn: &Connection, sender: &str) {
        for (path, live) in self.reqs.take_sender(sender) {
            if let Some(t) = live.task {
                t.cancel().await;
            }
            self.ev.emit(Level::Info, "request.closed", &format!("path={} by=left", q(&path)));
            self.unexport(conn, &path).await;
        }
    }

    async fn unexport(&self, conn: &Connection, path: &str) {
        match conn.object_server().remove::<Request, _>(path).await {
            Ok(true) => {}
            Ok(false) => self.ev.emit(Level::Warn, "request.not_exported", &format!("path={}", q(path))),
            Err(e) => self.ev.emit(Level::Warn, "request.unexport_failed", &format!("path={} error={}", q(path), q(&e.to_string()))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another uid than portald's own is refused with the portal's NotAllowed; the own uid passes.
    #[test]
    fn only_the_persons_uid_may_ask() {
        assert!(allowed(1000, 1000).is_ok());
        match allowed(1001, 1000) {
            Err(PortalError::NotAllowed(t)) => assert_eq!(t, "Portal operation not allowed: uid 1001 is not the person's"),
            other => panic!("uid 1001 passed or got another error: {other:?}"),
        }
        assert!(matches!(allowed(0, 1000), Err(PortalError::NotAllowed(_))), "root's programs are no person's either");
    }
}

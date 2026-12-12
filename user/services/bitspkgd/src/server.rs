//! The socket: one thread per client (R1: as many as come), its peer read once from the kernel's record of connect
//! and its right judged per changing request (`peer`), requests read with a size bound (settingsd's `read_line`),
//! every wait with a deadline (B4, RV-11, `usys::paced`: an idle client is closed after `IDLE`, a request must be
//! whole `LINE_WAIT` after its first byte, a client that stops reading is given up after `WRITE_WAIT`). The
//! deadlines are for the client's requests and its reading only: a long op's progress lines take as long as the
//! op.

use crate::Ctx;
use crate::ops::{self, REQUEST_MAX};
use settingsd::server::{IDLE, Line, read_line};
use std::io::{BufReader, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Binds `path` (mode 0666: everyone may ask, the peer check decides what). A socket left by an earlier run is
/// replaced; one another bitspkgd still answers on is not.
pub fn bind(path: &Path) -> Result<UnixListener, String> {
    if let Ok(m) = std::fs::symlink_metadata(path) {
        if !m.file_type().is_socket() {
            return Err(format!("{} ist kein Socket: nicht ersetzt", path.display()));
        }
        if UnixStream::connect(path).is_ok() {
            return Err(format!("{}: ein anderer bitspkgd antwortet dort schon", path.display()));
        }
        std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let l = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(l)
}

pub fn serve(l: UnixListener, cx: Arc<Ctx>) {
    for conn in l.incoming() {
        match conn {
            Ok(s) => {
                let cx = cx.clone();
                if let Err(e) = std::thread::Builder::new().name("pkg-client".into()).spawn(move || client(s, &cx)) {
                    crate::event("pkg.daemon.client_thread", &[("reason", &e.to_string())]);
                }
            }
            Err(e) => {
                crate::event("pkg.daemon.accept_failed", &[("reason", &e.to_string())]);
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn client(s: UnixStream, cx: &Arc<Ctx>) {
    let dropped = |e: std::io::Error| crate::event("pkg.daemon.client_dropped", &[("reason", &e.to_string())]);
    let caller = crate::peer::of(&s, &settingsd::peer::ProcFs, usys::label::on_disk);
    let uid = caller.uid;
    let peer = move || crate::peer::right(&caller);
    let rs = match s.try_clone() {
        Ok(rs) => rs,
        Err(e) => return dropped(e),
    };
    let mut rd = match usys::paced::Paced::new(rs, IDLE) {
        Ok(p) => BufReader::new(p),
        Err(e) => return dropped(e),
    };
    let mut w = s;
    loop {
        usys::paced::start_line(&mut rd);
        let line = match read_line(&mut rd, REQUEST_MAX) {
            Ok(Line::Text(t)) => t,
            Ok(Line::TooLong) => {
                let e = ops::err("bad_request", format!("Anfrage länger als {REQUEST_MAX} Bytes"));
                if let Err(e) = writeln!(w, "{}", e.to_text()) {
                    if !crate::peer_gone(&e) {
                        dropped(e);
                    }
                    return;
                }
                continue;
            }
            Ok(Line::End) => return,
            // A deadline or a client that hung up ends the connection.
            Err(e) => {
                if !crate::peer_gone(&e) && !usys::paced::deadline(&e) {
                    dropped(e);
                }
                return;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let mut ok = true;
        ops::handle(cx, &peer, uid, &line, &mut |j| {
            if ok
                && let Err(e) = writeln!(w, "{}", j.to_text())
            {
                ok = false;
                if !crate::peer_gone(&e) {
                    dropped(e);
                }
            }
            ok
        });
        if !ok {
            return;
        }
    }
}

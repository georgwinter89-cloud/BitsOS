//! PK-2 with PM-3: a package's rules live in permd (settings keys `perm.<name>.*` and the kernel's set). Install
//! asks permd to register them (every package: every foreign program has rules), removal to take them back
//! (`--keep-data` keeps the values for a later install). One JSON line per request on permd's control socket
//! (user/services/permd/src/control.rs); idempotent on permd's side, so a removal a cut interrupted asks again.

use crate::hooks::Hook;
use crate::manifest::Manifest;
use settingsd::json::Json;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

/// permd's control socket on BitsOS (root only).
pub const SOCKET: &str = "/run/bitsos/permd.sock";
const ANSWER_MAX: u64 = 64 * 1024;

pub struct Permd {
    pub socket: PathBuf,
}

impl Permd {
    pub fn request(&self, req: &Json) -> Result<(), String> {
        let j = crate::line::request(&self.socket, "permd", req, ANSWER_MAX)?;
        match j.get("ok").and_then(Json::as_bool) {
            Some(true) => Ok(()),
            _ => Err(format!("permd: {}", j.str("error").unwrap_or("no reason given"))),
        }
    }
}

impl Hook for Permd {
    fn what(&self) -> &'static str {
        "rules"
    }

    fn needed(&self, _: &[Manifest]) -> bool {
        true
    }

    fn ready(&self, _: &[Manifest]) -> Result<(), String> {
        UnixStream::connect(&self.socket).map(drop).map_err(|e| format!("permd not reachable at {} ({e}): the package's rules would stay behind", self.socket.display()))
    }

    fn install(&self, m: &Manifest) -> Result<(), String> {
        self.request(&Json::obj().with("op", "install").with("name", m.name.as_str()))
    }

    fn remove(&self, name: &str, _: &[Manifest], keep: bool) -> Result<(), String> {
        self.request(&Json::obj().with("op", "forget").with("name", name).with("keep", keep))
    }
}

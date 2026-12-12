//! One JSON request line to a local service's Unix socket and its one answer line: settingsd's protocol and
//! permd's control socket speak it alike. Every wait is bounded (B4: a CLI tool of class Normal).

use settingsd::json::{self, Json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

/// How long the service may take for each of the request and its answer.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Sends `req` to `who` at `socket` and reads its answer line (at most `max` bytes), parsed.
pub(crate) fn request(socket: &Path, who: &str, req: &Json, max: u64) -> Result<Json, String> {
    let s = UnixStream::connect(socket).map_err(|e| format!("{who} not reachable at {}: {e}", socket.display()))?;
    s.set_read_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
    let mut w = s.try_clone().map_err(|e| e.to_string())?;
    writeln!(w, "{}", req.to_text()).map_err(|e| format!("{who}: {e}"))?;
    let mut line = String::new();
    BufReader::new(s.take(max)).read_line(&mut line).map_err(|e| format!("{who}: {e}"))?;
    json::parse(line.trim()).map_err(|e| format!("{who} answered {:?}: {e}", line.trim()))
}

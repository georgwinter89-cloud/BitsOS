//! The file view's side: one request, one answer line. Called on a thread of its own (an eject writes the stick
//! back first, which takes as long as that takes).

use crate::{Answer, SOCKET, say};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

/// How long the answer may take: the write-back of what is still in memory for a slow stick, plus the flush.
const ANSWER_WAIT: Duration = Duration::from_secs(120);

/// Asks bitseject at `socket` to eject the stick mounted at `point`; Err: the service could not be asked (a
/// plain sentence for the status line).
pub fn ask_at(socket: &Path, point: &Path) -> Result<Answer, String> {
    let p = point.to_str().ok_or_else(|| say::NOT_A_STICK.to_string())?;
    let mut s = UnixStream::connect(socket).map_err(|e| format!("Der Auswerf-Dienst ist nicht erreichbar ({e})."))?;
    s.set_read_timeout(Some(ANSWER_WAIT)).map_err(|e| format!("Der Auswerf-Dienst ist nicht erreichbar ({e})."))?;
    s.write_all(format!("eject {p}\n").as_bytes()).map_err(|e| format!("Der Auswerf-Dienst nahm die Anfrage nicht an ({e})."))?;
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).map_err(|e| format!("Der Auswerf-Dienst antwortete nicht ({e})."))?;
    Answer::parse(&line).ok_or_else(|| format!("Der Auswerf-Dienst antwortete unverständlich: {:?}", line.trim_end()))
}

/// `ask_at` on BitsOS's socket.
pub fn ask(point: &Path) -> Result<Answer, String> {
    ask_at(Path::new(SOCKET), point)
}

//! portald's end of the dialog line (plan/CONTRACTS.md section 8): one connection to bitscomp's dialog socket per
//! request, the request's line out, the answer's line in. No time limit: a dialog stays open as long as the person
//! wants; the connection is dropped when the program closes the request or leaves the bus.

use crate::wire::{self, Answer};
use futures_util::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use std::path::Path;
use zruntime::SharedRuntime;
use zruntime::net::unix::UnixStream;

/// bitscomp's dialog socket beside its Wayland socket (`<wayland socket>.dialog`).
pub fn default_socket(runtime_dir: &Path) -> std::path::PathBuf {
    runtime_dir.join("wayland-bits-0.dialog")
}

/// Asks the dialog; whatever keeps it from answering is `Ended` with the reason (the portal's response 2).
pub async fn ask(socket: &Path, line: &str) -> Answer {
    match talk(socket, line).await {
        Ok(a) => a,
        Err(why) => Answer::Ended(why),
    }
}

async fn talk(socket: &Path, line: &str) -> Result<Answer, String> {
    let rt = SharedRuntime::current().map_err(|e| format!("runtime: {e}"))?;
    let s = UnixStream::connect(&rt, socket).await.map_err(|e| format!("the file dialog at {} does not answer ({e})", socket.display()))?;
    let (r, mut w) = s.split();
    let mut out = line.to_string();
    out.push('\n');
    w.write_all(out.as_bytes()).await.map_err(|e| format!("sending the request: {e}"))?;
    let mut answer = String::new();
    let n = BufReader::new(r).take(wire::MAX_LINE as u64 + 1).read_line(&mut answer).await.map_err(|e| format!("reading the answer: {e}"))?;
    if n == 0 {
        return Err("the file dialog closed without an answer".into());
    }
    if !answer.ends_with('\n') {
        return Err(if n > wire::MAX_LINE { "the answer is too long".into() } else { "the file dialog closed in the middle of its answer".into() });
    }
    wire::answer(answer.trim_end())
}

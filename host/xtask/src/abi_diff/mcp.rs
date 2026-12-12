//! The MCP client abi-diff talks to V2 with: JSON-RPC over HTTP/1.1 with Content-Length, inside mutual TLS with
//! the pinned key (wave 65: bitsmcp is the one way in; `tls`).

use super::json::{Json, jstr};
use super::tls;
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;

/// Where V2's MCP service is: the QEMU forward on 127.0.0.1 (the build tree's test key, `--test-pairing`), or
/// `--remote` with `--tls`.
#[derive(Clone)]
pub(super) struct Target {
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) token: String,
    pub(super) tls: Arc<rustls::ClientConfig>,
}

pub(super) struct Mcp {
    pub(super) t: Target,
    pub(super) conn: Option<tls::Stream>,
    pub(super) id: u64,
}

impl Mcp {
    pub(super) fn post(&mut self, body: &str) -> Result<String, String> {
        for attempt in 0..2 {
            if self.conn.is_none() {
                self.conn = Some(tls::connect(&self.t.tls, &self.t.host, self.t.port, Duration::from_secs(120))?);
            }
            let s = self.conn.as_mut().ok_or("no connection")?;
            let req = format!(
                "POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                self.t.host,
                self.t.token,
                body.len()
            );
            match s.write_all(req.as_bytes()).map_err(|e| e.to_string()).and_then(|_| read_response(s)) {
                Ok((status, close, text)) => {
                    if close {
                        self.conn = None;
                    }
                    if status != 200 {
                        return Err(format!("HTTP {status}: {text}"));
                    }
                    return Ok(text);
                }
                Err(e) => {
                    self.conn = None;
                    if attempt == 1 {
                        return Err(e);
                    }
                }
            }
        }
        Err("unreachable".into())
    }

    pub(super) fn rpc(&mut self, method: &str, params: &str) -> Result<Json, String> {
        self.id += 1;
        let body = format!(r#"{{"jsonrpc":"2.0","id":{},"method":{},"params":{params}}}"#, self.id, jstr(method));
        let t = self.post(&body)?;
        let j = Json::parse(&t).map_err(|e| format!("{method}: bad JSON ({e}): {t}"))?;
        if let Some(e) = j.get("error") {
            return Err(format!("{method}: {e:?}"));
        }
        j.get("result").cloned().ok_or_else(|| format!("{method}: no result: {t}"))
    }

    /// tools/call: (isError, the text items joined).
    pub(super) fn tool(&mut self, name: &str, args: &str) -> Result<(bool, String), String> {
        let r = self.rpc("tools/call", &format!(r#"{{"name":{},"arguments":{args}}}"#, jstr(name)))?;
        let text = match r.get("content") {
            Some(Json::Arr(items)) => items.iter().filter_map(|i| i.get("text").and_then(Json::as_str)).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        };
        Ok((r.get("isError") == Some(&Json::Bool(true)), text))
    }
}

/// Reads one HTTP/1.1 response with Content-Length: (status, server closes, body).
fn read_response(s: &mut impl Read) -> Result<(u16, bool, String), String> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() > 1 << 20 {
            return Err("HTTP head too long".into());
        }
        let n = s.read(&mut chunk).map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            return Err("connection closed".into());
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let status: u16 = head.split_whitespace().nth(1).and_then(|x| x.parse().ok()).ok_or_else(|| format!("bad status line: {head}"))?;
    let mut len = 0usize;
    let mut close = false;
    for l in head.lines().skip(1) {
        if let Some((k, v)) = l.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => len = v.trim().parse().map_err(|_| "bad Content-Length")?,
                "connection" => close = v.trim().eq_ignore_ascii_case("close"),
                _ => {}
            }
        }
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        let n = s.read(&mut chunk).map_err(|e| format!("read body: {e}"))?;
        if n == 0 {
            return Err("connection closed in the body".into());
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    Ok((status, close, String::from_utf8_lossy(&body).into_owned()))
}

//! fetch's side of a connection through httpc: its time limits (`--timeout` for the connect phase and the longest
//! silence while sending or receiving, `--max-time` for the whole run), the request's headers, and the mapping of
//! httpc's errors to fetch's exit codes.

use crate::{Code, Fail, Res};
use httpc::tls::ClientConfig;
use httpc::{Conn, Ctl, NetError, Url};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// fetch is never cancelled from outside: only its limits end a wait.
static NEVER: fn() -> bool = || false;

pub fn open(url: &Url, timeout: Duration, end: Option<Instant>, tls: Option<&Arc<ClientConfig>>) -> Res<Conn<'static>> {
    // The body goes to a file piece by piece; `--max-size` bounds it, not memory.
    let ctl = Ctl { deadline: end, idle: Some(timeout), budget: usize::MAX, cancel: &NEVER };
    let addrs = httpc::resolve(url, timeout, &ctl).map_err(|e| fail(e, "name lookup", timeout))?;
    let c = Conn::open(url, &addrs, tls, timeout, ctl).map_err(|e| fail(e, "connect", timeout))?;
    if let Some(why) = c.nodelay_failed() {
        crate::report("nodelay.failed", &format!("err={}", svcevents::q(why)));
    }
    Ok(c)
}

/// fetch's headers after Host and `Connection: close`: another Accept for UPDATE (GitHub's API hands a release
/// asset out for `application/octet-stream`) and a bearer token (`--auth-stdin`). httpc refuses a line break in
/// any of them (header injection).
pub fn headers(accept: Option<&str>, bearer: Option<&str>) -> Vec<(String, String)> {
    let mut h = vec![("User-Agent".to_string(), format!("fetch/{} (BitsOS)", env!("CARGO_PKG_VERSION"))), ("Accept".to_string(), accept.unwrap_or("*/*").to_string())];
    if let Some(t) = bearer {
        h.push(("Authorization".to_string(), format!("Bearer {t}")));
    }
    h.push(("Accept-Encoding".to_string(), "identity".to_string()));
    h
}

/// The exit code and message of an error; `what` names the step a cut connection interrupted.
pub fn fail(e: NetError, what: &str, timeout: Duration) -> Fail {
    match e {
        NetError::Dns(m) => Fail(Code::Dns, m),
        NetError::Connect(m) => Fail(Code::Connect, m),
        NetError::NoAnswer(m) => Fail(Code::Timeout, m),
        NetError::Tls(m) => Fail(Code::Tls, format!("TLS: {m}")),
        NetError::Clock(m) => Fail(Code::Clock, format!("certificate not valid at this time ({m}); check the system clock or use --verify-time")),
        NetError::Timeout => Fail(Code::Timeout, "the whole run took longer than --max-time".into()),
        NetError::Silent => Fail(Code::Timeout, format!("nothing received for {} s", timeout.as_secs())),
        // NEVER above: no wait of fetch's is cancelled.
        NetError::Cancelled => Fail(Code::Timeout, "cancelled".into()),
        NetError::Send(m) => Fail(Code::Connect, format!("sending the request: {m}")),
        NetError::Cut(m) => Fail(Code::Protocol, format!("{what}: {m}")),
        NetError::Protocol(m) => Fail(Code::Protocol, m),
        NetError::TooBig => Fail(Code::Size, "the answer is larger than this machine can hold".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Accept fetch was given and the bearer token go out as one header line each, no Authorization goes
    /// without a token, and a token with a line break is refused; without it UPDATE's asset download or its token
    /// rule would break.
    #[test]
    fn accept_and_bearer_are_one_line_each() {
        let head = |h: Vec<(String, String)>| String::from_utf8(httpc::http::request_head("GET", "api:443", "/x", &h, None).unwrap()).unwrap();
        let r = head(headers(Some("application/octet-stream"), Some("tok_1")));
        assert!(r.contains("\r\nAccept: application/octet-stream\r\nAuthorization: Bearer tok_1\r\nAccept-Encoding: identity\r\n"), "{r}");
        assert!(!head(headers(None, None)).contains("Authorization"));
        assert!(httpc::http::request_head("GET", "h", "/", &headers(None, Some("a\r\nX: y")), None).is_err());
    }
}

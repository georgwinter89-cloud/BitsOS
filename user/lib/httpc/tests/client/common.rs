//! Local servers on 127.0.0.1 (port 0: no range to share) that answer one connection the way a test scripts it.

use httpc::{Conn, Ctl, NetError, Url};
use std::io::Read;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub static NEVER: fn() -> bool = || false;

/// A listener whose first connection goes to `f`.
pub fn serve_once(f: impl FnOnce(TcpStream) + Send + 'static) -> (SocketAddr, JoinHandle<()>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let a = l.local_addr().unwrap();
    let t = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        f(s)
    });
    (a, t)
}

/// Reads a request head (up to its empty line) and returns it as text.
pub fn read_head(s: &mut TcpStream) -> String {
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut got = Vec::new();
    let mut b = [0u8; 1];
    while !got.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).unwrap() == 0 {
            break;
        }
        got.push(b[0]);
    }
    String::from_utf8_lossy(&got).into_owned()
}

/// A deadline `secs` from now, no idle limit, a large budget, never cancelled.
pub fn ctl(secs: f64) -> Ctl<'static> {
    Ctl { deadline: Some(Instant::now() + Duration::from_secs_f64(secs)), idle: None, budget: 1 << 20, cancel: &NEVER }
}

pub fn open<'a>(url: &str, at: SocketAddr, tls: Option<&Arc<httpc::tls::ClientConfig>>, ctl: Ctl<'a>) -> Result<(Url, Conn<'a>), NetError> {
    let u = Url::parse(url).unwrap();
    let c = Conn::open(&u, &[at], tls, Duration::from_secs(5), ctl)?;
    Ok((u, c))
}

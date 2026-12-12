//! A server on 127.0.0.1:0 with two routes, its notes kept for the test, stopped when the test ends; a raw client
//! that reads answers by their Content-Length.

use httpd::{Answer, Limits, Server};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

pub struct Up {
    pub srv: Arc<Server>,
    pub at: SocketAddr,
    pub notes: Arc<Mutex<Vec<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Up {
    fn drop(&mut self) {
        self.srv.stop();
        if let Some(t) = self.thread.take() {
            t.join().unwrap();
        }
    }
}

pub fn limits() -> Limits {
    Limits::new(8, 1024)
}

/// The server with `GET /status` and `POST /items` (it answers the body's length and the query), then `more`.
pub fn up(limits: Limits, more: impl FnOnce(Server) -> Server) -> Up {
    let notes = Arc::new(Mutex::new(Vec::new()));
    let n = notes.clone();
    let srv = Server::new(limits, &["127.0.0.1", "localhost"], move |name, text| n.lock().unwrap().push(format!("{name}: {text}")))
        .route("GET", "/status", |_| Answer::json(200, "{\"ok\":true}".into()))
        .route("POST", "/items", |r| Answer::bytes(201, "text/plain", format!("{} {}", r.body.len(), r.query).into_bytes()));
    let srv = Arc::new(more(srv));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    let s2 = srv.clone();
    let thread = Some(std::thread::spawn(move || s2.serve(l)));
    Up { srv, at, notes, thread }
}

pub fn connect(at: SocketAddr) -> TcpStream {
    let s = TcpStream::connect(at).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s
}

/// A request with `Host: 127.0.0.1:<port>` unless `extra` names its own Host.
pub fn req(at: SocketAddr, method: &str, target: &str, extra: &[&str], body: &str) -> Vec<u8> {
    let mut s = format!("{method} {target} HTTP/1.1\r\n");
    if !extra.iter().any(|h| h.to_ascii_lowercase().starts_with("host:")) {
        s.push_str(&format!("Host: 127.0.0.1:{}\r\n", at.port()));
    }
    if !body.is_empty() {
        s.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    for h in extra {
        s.push_str(h);
        s.push_str("\r\n");
    }
    s.push_str("\r\n");
    s.push_str(body);
    s.into_bytes()
}

/// One answer: (status, head, body); status 0 when the connection closed first.
pub fn answer(s: &mut TcpStream) -> (u16, String, Vec<u8>) {
    let (status, head) = answer_head(s);
    if status == 0 {
        return (0, head, Vec::new());
    }
    let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).unwrap();
    (status, head, body)
}

/// Only an answer's head (as for HEAD): (status, head); status 0 when the connection closed first.
pub fn answer_head(s: &mut TcpStream) -> (u16, String) {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match s.read(&mut b) {
            Ok(1) => head.push(b[0]),
            _ => return (0, String::from_utf8_lossy(&head).into_owned()),
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    (head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0), head)
}

/// One request on a new connection; the answer.
pub fn ask(at: SocketAddr, bytes: &[u8]) -> (u16, String, Vec<u8>) {
    let mut s = connect(at);
    s.write_all(bytes).unwrap();
    answer(&mut s)
}

/// True when the server closed the connection (EOF or a reset) within the read timeout.
pub fn closed(s: &mut TcpStream) -> bool {
    let mut b = [0u8; 1];
    match s.read(&mut b) {
        Ok(0) => true,
        Ok(_) => false,
        Err(e) => !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut),
    }
}

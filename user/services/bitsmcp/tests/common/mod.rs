//! Shared pieces of bitsmcp's socket tests: a fake gate (the kernel's gate commands with two fake tools, the
//! installer's yes to every pairing), a service on 127.0.0.1 with its TLS keys in a folder of the test's own (a
//! desk paired already, or not yet), plain and TLS clients, HTTP heads.
#![allow(dead_code, reason = "every test binary includes this module and uses only a part of it")]

use bitsmcp::link::{EACCES, EPERM, Link, Pool};
use bitsmcp::serve::{self, Limits, Service};
use bitsmcp::{cert, keys, tls::Tls};
use mcp_wire::gate::{self, Command, Listed};
use mcp_wire::{Json, Safety, ToolOutput};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const TOKEN: &str = "service-test-token";
pub const CALL: &str = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"hw_info","arguments":{"section":"cpu"}}}"#;
pub const PING: &str = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
/// What `hw_info {"section":"big"}` answers: more than any socket buffer takes.
pub const BIG: usize = 3_500_000;

#[derive(Default)]
pub struct Seen {
    pub answered: AtomicUsize,
    /// Token checks the gate was asked for (each failed one holds a gate session 100 ms in the kernel).
    pub auths: AtomicUsize,
    pub calls: Mutex<Vec<String>>,
    /// Pairings asked at the keyboard (the installer's `pair_client`).
    pub pairs: AtomicUsize,
}

struct FakeGate {
    authed: bool,
    seen: Arc<Seen>,
}

pub fn listed() -> Vec<Listed> {
    let t = |name: &str, schema: &str, safety, installer| Listed { name: name.into(), description: format!("{name} tool"), schema: schema.into(), owner: "MC".into(), safety, verified: true, pid: None, service: false, installer };
    vec![t("hw_info", r#"{"type":"object","properties":{"section":{"type":"string"}}}"#, Safety::Read, false), t("reload", r#"{"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}"#, Safety::Change, true)]
}

impl Link for FakeGate {
    fn command(&mut self, line: &[u8]) -> Result<String, i32> {
        match gate::parse_command(line).ok_or(22)? {
            Command::List { .. } => Ok(gate::encode_list_answer(&listed())),
            Command::Auth { token, .. } => {
                self.seen.auths.fetch_add(1, Ordering::SeqCst);
                self.authed = token == TOKEN.as_bytes();
                if self.authed {
                    return Ok("ok\n".into());
                }
                // As the kernel's gate: a wrong token holds the session this long.
                std::thread::sleep(Duration::from_nanos(gate::AUTH_FAIL_NS));
                Err(EACCES)
            }
            Command::Answered if self.authed => {
                self.authed = false;
                self.seen.answered.fetch_add(1, Ordering::SeqCst);
                Ok("ok\n".into())
            }
            Command::Answered => Err(EPERM),
            Command::Call(r) if self.authed && r.tool == "hw_info" => {
                self.seen.calls.lock().unwrap().push(format!("{} {} {}", r.tool, r.args.to_string(), r.peer));
                let section = r.args.get("section").and_then(Json::as_str).unwrap_or("all").to_string();
                if section == "slow" {
                    std::thread::sleep(Duration::from_millis(1000));
                }
                let text = if section == "big" { "x".repeat(BIG) } else { format!("cpu facts for {section}") };
                Ok(gate::encode_result(&Ok(Ok(vec![ToolOutput::Text(text)]))))
            }
            // Georg's yes at the keyboard to every pairing (bitsmcp asks before it writes anything).
            Command::Install(r) if self.authed && r.tool == mcp_wire::access::PAIR_CLIENT => {
                self.seen.pairs.fetch_add(1, Ordering::SeqCst);
                Ok(gate::encode_result(&Ok(Ok(vec![ToolOutput::Text("yes: confirmed at the machine".into())]))))
            }
            Command::Call(_) | Command::Install(_) => Err(EPERM),
            Command::Hello => Err(22),
            // The installer's own commands: bitsmcp never sends them, and the real gate refuses them to it.
            Command::Claim | Command::Next { .. } | Command::Decide(_) | Command::Grants(_) => Err(EPERM),
            Command::Access { .. } => Err(EACCES),
        }
    }
}

/// A key folder of the test's own (removed first).
pub fn key_dir(name: &str) -> std::path::PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!("bitsmcp-tls-{name}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// A running service and what a test needs to reach it.
pub struct Started {
    pub port: u16,
    pub svc: Arc<Service>,
    pub seen: Arc<Seen>,
    pub tls: Arc<Tls>,
    /// The service's certificate (the pin).
    pub server: Vec<u8>,
    /// The desk's key and certificate: paired by `paired`, not yet by `unpaired`.
    pub desk: (Vec<u8>, Vec<u8>),
    pub dir: std::path::PathBuf,
}

impl Started {
    /// A TLS connection of the desk (pinned to the service's key).
    pub fn conn(&self) -> Tls13 {
        tls_client(self.port, &self.server, Some(&self.desk))
    }
    pub fn plain(&self) -> Plain {
        Conn::new(TcpStream::connect(("127.0.0.1", self.port)).unwrap())
    }
    pub fn end(self) {
        self.svc.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A service whose desk is paired already (TLS only from the first connection).
pub fn paired(conns: usize, sessions: usize, tweak: impl FnOnce(&mut Limits)) -> Started {
    let s = unpaired(conns, sessions, tweak);
    s.tls.pair(&s.desk.1).unwrap();
    s
}

/// A service before its one-time pairing: plain HTTP carries only `bitsos/pair`.
pub fn unpaired(conns: usize, sessions: usize, tweak: impl FnOnce(&mut Limits)) -> Started {
    let dir = key_dir("svc");
    let tls = Arc::new(Tls::new(keys::open(&dir).unwrap()).unwrap());
    serving(tls, dir, conns, sessions, tweak)
}

/// A service with the keys `tls` (read from `dir`, removed at `end`) and a fresh desk key.
pub fn serving(tls: Arc<Tls>, dir: std::path::PathBuf, conns: usize, sessions: usize, tweak: impl FnOnce(&mut Limits)) -> Started {
    let desk = cert::generate(&ring::rand::SystemRandom::new(), "bitsos-desk").unwrap();
    let seen = Arc::new(Seen::default());
    let links: Vec<Box<dyn Link>> = (0..sessions).map(|_| Box::new(FakeGate { authed: false, seen: seen.clone() }) as Box<dyn Link>).collect();
    let mut limits = Limits::new(conns);
    tweak(&mut limits);
    let svc = Service::new(Pool::new(links), limits, tls.clone());
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let s2 = svc.clone();
    std::thread::spawn(move || serve::run(l, s2));
    let server = tls.cert().to_vec();
    Started { port, svc, seen, tls, server, desk, dir }
}

/// A plain connection to the service from the loopback address `from` (127.0.0.x), so a test can be two hosts.
pub fn connect_from(from: std::net::Ipv4Addr, port: u16) -> Plain {
    use std::os::fd::FromRawFd;
    let addr = |ip: std::net::Ipv4Addr, port: u16| libc::sockaddr_in { sin_family: libc::AF_INET as libc::sa_family_t, sin_port: port.to_be(), sin_addr: libc::in_addr { s_addr: u32::from(ip).to_be() }, sin_zero: [0; 8] };
    let len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
    // SAFETY: a plain socket call; its descriptor is checked before use.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    assert!(fd >= 0, "socket: {}", std::io::Error::last_os_error());
    // SAFETY: the descriptor is new and owned by nothing else, so the stream may own and close it.
    let s = unsafe { TcpStream::from_raw_fd(fd) };
    let (src, dst) = (addr(from, 0), addr(std::net::Ipv4Addr::LOCALHOST, port));
    // SAFETY: `src` lives for the call and `len` is its size.
    assert_eq!(unsafe { libc::bind(fd, (&raw const src).cast(), len) }, 0, "bind {from}: {}", std::io::Error::last_os_error());
    // SAFETY: `dst` lives for the call and `len` is its size.
    assert_eq!(unsafe { libc::connect(fd, (&raw const dst).cast(), len) }, 0, "connect from {from}: {}", std::io::Error::last_os_error());
    Conn::new(s)
}

pub fn request(token: &str, body: &str) -> String {
    format!("POST /mcp HTTP/1.1\r\nHost: bitsos\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())
}

/// A socket under a test's connection: plain TCP, TLS over it, or a stream that wraps the TCP (access.rs records
/// what it sends).
pub trait Sock: Read + Write {
    fn tcp(&self) -> &TcpStream;
}

impl Sock for TcpStream {
    fn tcp(&self) -> &TcpStream {
        self
    }
}

impl<T: Sock> Sock for rustls::StreamOwned<rustls::ClientConnection, T> {
    fn tcp(&self) -> &TcpStream {
        self.sock.tcp()
    }
}

/// A test's connection: its stream and the bytes read past the last answer. One TLS read can hand back two
/// pipelined answers at once; what follows the first stays here for the next `answer`.
pub struct Conn<S> {
    pub s: S,
    rest: Vec<u8>,
}

impl<S> Conn<S> {
    pub fn new(s: S) -> Conn<S> {
        Conn { s, rest: Vec::new() }
    }
}

impl<S> std::ops::Deref for Conn<S> {
    type Target = S;
    fn deref(&self) -> &S {
        &self.s
    }
}

impl<S> std::ops::DerefMut for Conn<S> {
    fn deref_mut(&mut self) -> &mut S {
        &mut self.s
    }
}

impl<S: Read> Read for Conn<S> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        if self.rest.is_empty() {
            return self.s.read(b);
        }
        let n = b.len().min(self.rest.len());
        b[..n].copy_from_slice(&self.rest[..n]);
        self.rest.drain(..n);
        Ok(n)
    }
}

impl<S: Write> Write for Conn<S> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.s.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.s.flush()
    }
}

pub type Plain = Conn<TcpStream>;
pub type Tls13 = Conn<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>;

/// A plain or a TLS connection of the tests.
pub trait Wire: Read + Write {
    fn tcp(&self) -> &TcpStream;
    /// The bytes read past the last answer.
    fn rest(&mut self) -> &mut Vec<u8>;
}

impl<S: Sock> Wire for Conn<S> {
    fn tcp(&self) -> &TcpStream {
        self.s.tcp()
    }
    fn rest(&mut self) -> &mut Vec<u8> {
        &mut self.rest
    }
}

/// One answer: (status, head, body); Err: the bytes that came before the connection ended (or a read failed).
pub fn answer_or_end(s: &mut impl Wire) -> Result<(u16, String, String), Vec<u8>> {
    let mut buf = std::mem::take(s.rest());
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(h) = mcp_wire::http::head_end(&buf, 0) {
            let head = String::from_utf8_lossy(&buf[..h]).into_owned();
            let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
            if buf.len() >= h + len {
                let status = head[9..12].parse().unwrap();
                let body = String::from_utf8_lossy(&buf[h..h + len]).into_owned();
                *s.rest() = buf.split_off(h + len);
                return Ok((status, head, body));
            }
        }
        match s.read(&mut chunk) {
            Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
            _ => return Err(buf),
        }
    }
}

/// One answer: (status, head, body).
pub fn answer(s: &mut impl Wire) -> (u16, String, String) {
    s.tcp().set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    answer_or_end(s).unwrap_or_else(|got| panic!("closed before the answer: {:?}", String::from_utf8_lossy(&got)))
}

pub fn post(s: &mut impl Wire, token: &str, body: &str) -> (u16, String, Json) {
    s.write_all(request(token, body).as_bytes()).unwrap();
    let (st, head, b) = answer(s);
    (st, head, if b.is_empty() { Json::Null } else { Json::parse(&b).unwrap() })
}

/// Writes `data` and reads one answer: (status, head, whether the service closed afterwards).
pub fn ask(s: &mut impl Wire, data: &[u8]) -> (u16, String, bool) {
    s.write_all(data).unwrap();
    s.flush().unwrap();
    let (st, head, _) = answer(s);
    (st, head, ended(s, 3000))
}

/// The service closed `s` within `ms` (a read gives the end or an error).
pub fn ended(s: &mut impl Wire, ms: u64) -> bool {
    s.tcp().set_read_timeout(Some(Duration::from_millis(ms))).unwrap();
    let mut b = [0u8; 256];
    loop {
        match s.read(&mut b) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(e) => return !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut),
        }
    }
}

pub fn text(j: &Json) -> String {
    j.get("result").and_then(|r| r.get("content")).and_then(Json::as_array).and_then(|c| c.first()).and_then(|c| c.get("text")).and_then(Json::as_str).unwrap_or("").to_string()
}

pub fn is_error(j: &Json) -> Option<bool> {
    j.get("result").and_then(|r| r.get("isError")).and_then(Json::as_bool)
}

/// The `answered` count once it reached `n` (or after 5 s): the service writes the answer first and only then
/// sends `answered` to the gate (serve.rs, RB-6), so a client can read the answer a moment before the count moves.
pub fn answered_reaches(seen: &Seen, n: usize) -> usize {
    let end = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let v = seen.answered.load(Ordering::SeqCst);
        if v >= n || std::time::Instant::now() > end {
            return v;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The client side of a pinned key: only the server certificate it paired with passes.
#[derive(Debug)]
struct PinnedServer {
    cert: Vec<u8>,
    algs: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl rustls::client::danger::ServerCertVerifier for PinnedServer {
    fn verify_server_cert(&self, ee: &rustls::pki_types::CertificateDer<'_>, _: &[rustls::pki_types::CertificateDer<'_>], _: &rustls::pki_types::ServerName<'_>, _: &[u8], _: rustls::pki_types::UnixTime) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if ee.as_ref() == self.cert.as_slice() {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure))
        }
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &rustls::pki_types::CertificateDer<'_>, _: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.3 only".into()))
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &rustls::pki_types::CertificateDer<'_>, d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.algs)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algs.supported_schemes()
    }
}

/// A TLS client over `sock`: pinned to `server`, showing `client` (key, cert) if given.
pub fn tls_over<T: Sock>(sock: T, server: &[u8], client: Option<&(Vec<u8>, Vec<u8>)>) -> Conn<rustls::StreamOwned<rustls::ClientConnection, T>> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
    let p = bitsmcp::tls::provider();
    let pin = Arc::new(PinnedServer { cert: server.to_vec(), algs: p.signature_verification_algorithms });
    let b = rustls::ClientConfig::builder_with_provider(p).with_protocol_versions(&[&rustls::version::TLS13]).unwrap().dangerous().with_custom_certificate_verifier(pin);
    let cfg = match client {
        Some((k, c)) => b.with_client_auth_cert(vec![CertificateDer::from(c.clone())], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(k.clone()))).unwrap(),
        None => b.with_no_client_auth(),
    };
    let conn = rustls::ClientConnection::new(Arc::new(cfg), ServerName::try_from("bitsos").unwrap()).unwrap();
    sock.tcp().set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    Conn::new(rustls::StreamOwned::new(conn, sock))
}

/// A TLS client on a new connection to `port`.
pub fn tls_client(port: u16, server: &[u8], client: Option<&(Vec<u8>, Vec<u8>)>) -> Tls13 {
    tls_over(TcpStream::connect(("127.0.0.1", port)).unwrap(), server, client)
}

/// Everything the server sends after a request, until it closes (an error counts as the end): the bytes.
pub fn all_after(s: &mut impl Wire, req: &[u8]) -> Vec<u8> {
    s.tcp().set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut got = Vec::new();
    if s.write_all(req).and_then(|()| s.flush()).is_err() {
        return got;
    }
    let mut chunk = [0u8; 4096];
    loop {
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => return got,
            Ok(n) => got.extend_from_slice(&chunk[..n]),
        }
    }
}

pub fn pair_body(cert: &[u8]) -> String {
    let mut b = String::new();
    mcp_wire::b64::encode_into(cert, &mut b);
    format!(r#"{{"jsonrpc":"2.0","id":7,"method":"bitsos/pair","params":{{"certificate":"{b}"}}}}"#)
}

//! TLS: the right CA gets the answer; an unrelated CA, another name and a wrong clock are refused, also with a
//! fixed verification time (which replaces only the clock); a close without close_notify cuts a body framed by
//! the close; the bundle comes from the caller, then SSL_CERT_FILE.

use crate::certs::certs;
use crate::common::{ctl, open};
use httpc::tls::{ClientConfig, UnixTime, config};
use httpc::{NetError, Url, http};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// A TLS server for one connection: reads the request head, answers `answer`, and closes with close_notify or by
/// just closing the socket.
pub fn server(answer: &'static [u8], notify: bool) -> SocketAddr {
    let c = certs();
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&c.chain_pem).collect::<Result<_, _>>().unwrap();
    let key = PrivateKeyDer::from_pem_slice(&c.key_pem).unwrap();
    let cfg = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    serve_with(cfg, answer, notify)
}

/// `server` with the caller's TLS setup (pin.rs: a certificate whose key is not the one that signs).
pub fn serve_with(cfg: ServerConfig, answer: &'static [u8], notify: bool) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    std::thread::spawn(move || {
        let (tcp, _) = l.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut s = StreamOwned::new(ServerConnection::new(Arc::new(cfg)).unwrap(), tcp);
        let mut got = Vec::new();
        let mut b = [0u8; 1];
        while !got.ends_with(b"\r\n\r\n") {
            // A client that refused the certificate ends the handshake here: nothing more to serve.
            match s.read(&mut b) {
                Ok(1) => got.push(b[0]),
                _ => return,
            }
        }
        s.write_all(answer).unwrap();
        if notify {
            s.conn.send_close_notify();
        }
        s.flush().unwrap();
    });
    at
}

fn trust(ca: &std::path::Path, at: Option<UnixTime>) -> Arc<ClientConfig> {
    config(ca.to_str().unwrap(), at).unwrap()
}

fn now() -> UnixTime {
    UnixTime::since_unix_epoch(SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap())
}

pub fn get(url: &str, at: SocketAddr, tls: &Arc<ClientConfig>) -> Result<(u16, Vec<u8>), NetError> {
    let (u, c) = open(url, at, Some(tls), ctl(5.0))?;
    let mut r = http::get(c, &u, "/", &[])?;
    Ok((r.status, r.read_all()?))
}

pub const HELLO: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";

/// The test CA's certificate for localhost and 127.0.0.1 is taken, by name and by address.
#[test]
fn the_right_ca_gets_the_answer() {
    let at = server(HELLO, true);
    assert_eq!(get(&format!("https://localhost:{}/", at.port()), at, &trust(&certs().ca, None)), Ok((200, b"hello".to_vec())));
    let at = server(HELLO, true);
    assert_eq!(get(&format!("https://{at}/"), at, &trust(&certs().ca, None)), Ok((200, b"hello".to_vec())));
}

/// A server whose CA is not in the bundle is refused with `Tls`, before any request goes out.
#[test]
fn an_unrelated_ca_is_refused() {
    let at = server(HELLO, true);
    let e = get(&format!("https://localhost:{}/", at.port()), at, &trust(&certs().other_ca, None)).unwrap_err();
    assert!(matches!(&e, NetError::Tls(m) if m.contains("UnknownIssuer")), "{e:?}");
}

/// A certificate for another name is refused, though the address is the one the caller gave.
#[test]
fn another_name_is_refused() {
    let at = server(HELLO, true);
    let e = get(&format!("https://other.example:{}/", at.port()), at, &trust(&certs().ca, None)).unwrap_err();
    assert!(matches!(&e, NetError::Tls(m) if m.contains("not valid for name")), "{e:?}");
}

/// A clock before the certificate is `Clock` (fetch exit 6), and a fixed verification time replaces only the
/// clock: at a good time the answer comes, and an unrelated CA or another name is still refused.
#[test]
fn a_fixed_time_replaces_only_the_clock() {
    let at = server(HELLO, true);
    let e = get(&format!("https://localhost:{}/", at.port()), at, &trust(&certs().ca, Some(UnixTime::since_unix_epoch(Duration::from_secs(1_000_000_000))))).unwrap_err();
    assert!(matches!(e, NetError::Clock(_)), "{e:?}");
    let at = server(HELLO, true);
    assert_eq!(get(&format!("https://localhost:{}/", at.port()), at, &trust(&certs().ca, Some(now()))), Ok((200, b"hello".to_vec())));
    let at = server(HELLO, true);
    let e = get(&format!("https://localhost:{}/", at.port()), at, &trust(&certs().other_ca, Some(now()))).unwrap_err();
    assert!(matches!(e, NetError::Tls(_)), "{e:?}");
    let at = server(HELLO, true);
    let e = get(&format!("https://other.example:{}/", at.port()), at, &trust(&certs().ca, Some(now()))).unwrap_err();
    assert!(matches!(e, NetError::Tls(_)), "{e:?}");
}

/// A body framed by the close ends whole only with close_notify; a server that just closes may have been cut
/// (a truncation attack), so that is `Cut` (fetch's truncated_tls_close case, now assist's rule too).
#[test]
fn a_close_without_close_notify_cuts_a_body_framed_by_the_close() {
    let tls = trust(&certs().ca, None);
    let at = server(b"HTTP/1.1 200 OK\r\n\r\nall of it", true);
    assert_eq!(get(&format!("https://localhost:{}/", at.port()), at, &tls), Ok((200, b"all of it".to_vec())));
    let at = server(b"HTTP/1.1 200 OK\r\n\r\npart", false);
    assert!(matches!(get(&format!("https://localhost:{}/", at.port()), at, &tls), Err(NetError::Cut(_))));
}

/// `read_all_to_close` (fritzd's, for the FRITZ!Box that never sends close_notify) takes a close without
/// close_notify as the end of a body framed by the close, but a body framed by its length that stops early is
/// still `Cut`.
#[test]
fn read_all_to_close_ends_only_a_body_framed_by_the_close() {
    let tls = trust(&certs().ca, None);
    let to_close = |at: SocketAddr| -> Result<Vec<u8>, NetError> {
        let (u, c) = open(&format!("https://localhost:{}/", at.port()), at, Some(&tls), ctl(5.0))?;
        http::get(c, &u, "/", &[])?.read_all_to_close()
    };
    assert_eq!(to_close(server(b"HTTP/1.1 200 OK\r\n\r\n<List></List>", false)), Ok(b"<List></List>".to_vec()));
    assert_eq!(to_close(server(b"HTTP/1.1 200 OK\r\n\r\n<List></List>", true)), Ok(b"<List></List>".to_vec()));
    assert!(matches!(to_close(server(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\npart", false)), Err(NetError::Cut(_))));
}

/// An https address without a TLS setup is refused, never sent in plain text.
#[test]
fn https_without_a_setup_is_refused() {
    let at = server(HELLO, true);
    let u = Url::parse(&format!("https://localhost:{}/", at.port())).unwrap();
    assert!(matches!(httpc::Conn::open(&u, &[at], None, Duration::from_secs(5), ctl(5.0)), Err(NetError::Tls(_))));
}

/// A bundle with no certificate in it is an error, not an empty trust store; the caller's own file comes first.
#[test]
fn an_empty_bundle_is_refused() {
    let empty = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("empty-{}.pem", std::process::id()));
    std::fs::write(&empty, "").unwrap();
    let e = config(empty.to_str().unwrap(), None).unwrap_err();
    assert!(e.contains("no usable certificate"), "{e}");
    assert_eq!(httpc::tls::bundle_path(Some("/own.pem")), Ok("/own.pem".to_string()));
}

/// `SSL_CERT_FILE` comes before the system's bundles (the OpenSSL convention). It is checked in a child run of
/// this test binary, so no test changes its own environment while others run.
#[test]
fn ssl_cert_file_comes_before_the_system_bundle() {
    if let Ok(want) = std::env::var("HTTPC_TEST_WANT_BUNDLE") {
        assert_eq!(httpc::tls::bundle_path(None), Ok(want));
        return;
    }
    let file = certs().ca.to_str().unwrap().to_string();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tls::ssl_cert_file_comes_before_the_system_bundle", "--test-threads", "1"])
        .env("SSL_CERT_FILE", &file)
        .env("HTTPC_TEST_WANT_BUNDLE", &file)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("1 passed"), "{text}{}", String::from_utf8_lossy(&out.stderr));
}

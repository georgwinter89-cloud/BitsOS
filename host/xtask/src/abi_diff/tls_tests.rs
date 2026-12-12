//! The pin decides: a local rustls server with the test keys' server key is reached with its pin and refused with
//! another one, in the handshake, before a byte of a request.
use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;

fn keys(name: &str) -> PathBuf {
    crate::util::need_tools("abi_diff tls tests", &[("node", "nodejs")]);
    let d = std::env::temp_dir().join(format!("xt-abi-tls-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let st = std::process::Command::new("node").current_dir(crate::util::root()).arg("host/tests/lib/mcp-test-keys.mjs").arg(&d).output().unwrap();
    assert!(st.status.success(), "{}", String::from_utf8_lossy(&st.stderr));
    d
}

/// Serves one connection with the store's server key: answers "pong" to whatever comes; returns what it read.
fn serve(store: &Path) -> (u16, std::thread::JoinHandle<Result<Vec<u8>, String>>) {
    let key = std::fs::read(store.join("stick/server.key")).unwrap();
    let crt = std::fs::read(store.join("stick/server.crt")).unwrap();
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(crt)], PrivateKeyDer::Pkcs8(key.into()))
        .unwrap();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (tcp, _) = l.accept().map_err(|e| e.to_string())?;
        let mut s = rustls::StreamOwned::new(rustls::ServerConnection::new(Arc::new(cfg)).map_err(|e| e.to_string())?, tcp);
        let mut got = [0u8; 4];
        s.read_exact(&mut got).map_err(|e| e.to_string())?;
        s.write_all(b"pong").map_err(|e| e.to_string())?;
        s.flush().map_err(|e| e.to_string())?;
        Ok(got.to_vec())
    });
    (port, h)
}

/// abi_diff's TLS client reaches the pinned key and refuses another before anything is sent.
#[test]
fn the_pinned_key_is_reached_and_another_is_refused_before_anything_is_sent() {
    let (a, b) = (keys("a"), keys("b"));
    let (port, h) = serve(&a);
    let mut s = connect(&config(&a, "127.0.0.1").unwrap(), "127.0.0.1", port, Duration::from_secs(10)).unwrap();
    s.write_all(b"ping").unwrap();
    let mut back = [0u8; 4];
    s.read_exact(&mut back).unwrap();
    assert_eq!((&back, h.join().unwrap().unwrap()), (b"pong", b"ping".to_vec()));
    // The store of another pairing pins another key: the handshake fails, the server reads nothing.
    let (port, h) = serve(&a);
    let e = connect(&config(&b, "127.0.0.1").unwrap(), "127.0.0.1", port, Duration::from_secs(10)).err().unwrap();
    assert!(e.contains("TLS handshake") && e.contains("certificate"), "{e}");
    assert!(h.join().unwrap().is_err(), "nothing was sent");
    for d in [a, b] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// abi_diff names key stores and pins as host/mcp/mcp-keys.mjs does.
#[test]
fn stores_and_pins_are_named_as_mcp_keys_names_them() {
    assert_eq!(pin_file(Path::new("/s"), "192.168.100.113:8766"), Path::new("/s/pins/192.168.100.113.der"));
    assert_eq!(pin_file(Path::new("/s"), "127.0.0.1"), Path::new("/s/pins/127.0.0.1.der"));
    assert_eq!(pin_file(Path::new("/s"), "mini pc"), Path::new("/s/pins/mini_pc.der"));
    assert_eq!(store_of("/x/store").unwrap(), Path::new("/x/store"));
    let e = config(Path::new("/nonexistent-store"), "127.0.0.1").err().unwrap();
    assert!(e.contains("pins/127.0.0.1.der") && e.contains("pair first"), "{e}");
}

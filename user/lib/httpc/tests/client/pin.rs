//! The pinned verifier (`httpc::pin`): the first contact takes the certificate and names its hash, the same hash
//! connects again, another is refused and named, and the handshake's signature is still checked against the
//! presented certificate's key.

use crate::certs::certs;
use crate::tls::{HELLO, get, serve_with, server};
use httpc::NetError;
use httpc::pin::{config, sha256};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::ServerConfig;
use std::sync::Arc;

fn leaf_hash() -> [u8; 32] {
    let der = CertificateDer::pem_slice_iter(&certs().chain_pem).next().unwrap().unwrap();
    sha256(&der)
}

/// Without a pin the certificate is taken and its hash shows up; with that hash it connects again; with another
/// hash it is refused before the request goes out, and the hash it saw is the server's (so the caller can say
/// "changed" and show the new one).
#[test]
fn the_first_contact_pins_and_a_different_certificate_is_refused() {
    let at = server(HELLO, true);
    let (tls, seen) = config(None).unwrap();
    assert_eq!(get(&format!("https://{at}/"), at, &tls), Ok((200, b"hello".to_vec())));
    assert_eq!(seen.get(), Some(leaf_hash()));
    let at = server(HELLO, true);
    let (tls, seen) = config(Some(leaf_hash())).unwrap();
    assert_eq!(get(&format!("https://{at}/"), at, &tls), Ok((200, b"hello".to_vec())));
    assert_eq!(seen.get(), Some(leaf_hash()));
    let at = server(HELLO, true);
    let (tls, seen) = config(Some([7; 32])).unwrap();
    let e = get(&format!("https://{at}/"), at, &tls).unwrap_err();
    assert!(matches!(&e, NetError::Tls(m) if m.contains("ApplicationVerificationFailure")), "{e:?}");
    assert_eq!(seen.get(), Some(leaf_hash()));
}

/// Presents the test leaf certificate but signs the handshake with another key.
#[derive(Debug)]
struct WrongKey(Arc<CertifiedKey>);

impl ResolvesServerCert for WrongKey {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

/// A server that shows the pinned certificate without holding its key is refused: the pin replaces the chain
/// check, not the proof of the key. Without the signature check a copy of the box's public certificate would pass.
#[test]
fn the_pinned_certificate_without_its_key_is_refused() {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&certs().chain_pem).collect::<Result<_, _>>().unwrap();
    let other = std::fs::read(certs().other_ca.with_extension("key")).unwrap();
    let key = provider.key_provider.load_private_key(PrivateKeyDer::from_pem_slice(&other).unwrap()).unwrap();
    let cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(WrongKey(Arc::new(CertifiedKey::new(chain, key)))));
    let at = serve_with(cfg, HELLO, true);
    let (tls, seen) = config(Some(leaf_hash())).unwrap();
    let e = get(&format!("https://{at}/"), at, &tls).unwrap_err();
    assert!(matches!(&e, NetError::Tls(m) if m.contains("BadSignature") || m.contains("signature")), "{e:?}");
    assert_eq!(seen.get(), Some(leaf_hash()), "the certificate itself matched the pin");
}

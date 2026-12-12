//! A second verifier beside the CA bundle's (`tls::config`): one server certificate pinned by its SHA-256, for one
//! host on the LAN whose certificate is self-signed (the FRITZ!Box, plan/spec/tv-block.md 4.2). The caller pins it
//! on first contact (`want` None: the certificate is taken and its hash kept in `Seen`) and gives the hash from then
//! on; a different certificate is refused. Chain, name and dates are not what makes such a certificate trusted, its
//! hash is; the handshake's signature is still checked against the presented certificate's key, so only the holder
//! of that key gets through. The CA bundle's path stays as it is for every other caller.

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme};
use std::sync::{Arc, Mutex, PoisonError};

/// The hash of the last certificate a server of this setup presented (also a refused one, so the caller can tell
/// "changed" from other TLS errors and name the new hash).
#[derive(Debug, Default)]
pub struct Seen(Mutex<Option<[u8; 32]>>);

impl Seen {
    pub fn get(&self) -> Option<[u8; 32]> {
        // A holder that panicked left a whole value (one assignment).
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug)]
struct Pinned {
    want: Option<[u8; 32]>,
    seen: Arc<Seen>,
    algs: WebPkiSupportedAlgorithms,
}

/// The SHA-256 of a certificate as it came (DER).
pub fn sha256(der: &[u8]) -> [u8; 32] {
    let d = ring::digest::digest(&ring::digest::SHA256, der);
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

/// The client setup that pins `want` (None: the first contact, which takes the certificate it gets), and where the
/// presented certificate's hash shows up.
pub fn config(want: Option<[u8; 32]>) -> Result<(Arc<ClientConfig>, Arc<Seen>), String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let seen = Arc::new(Seen::default());
    let v = Pinned { want, seen: seen.clone(), algs: provider.signature_verification_algorithms };
    let mut cfg = ClientConfig::builder_with_provider(provider.clone() as Arc<CryptoProvider>)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS setup: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(v))
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((Arc::new(cfg), seen))
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let got = sha256(end_entity);
        *self.seen.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(got);
        match self.want {
            Some(w) if w != got => Err(rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)),
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.algs)
    }

    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

//! Wave 65: abi-diff reaches V2 through bitsmcp over mutual TLS 1.3, as host/mcp/mcp-call.mjs speaks it: this
//! host's key from a key store (client.key, PKCS#8 PEM; client.crt, PEM), the machine's certificate pinned
//! (pins/<host>.der, the port left out, as mcp-keys.mjs names it). A server that shows another key is refused in
//! the handshake, before anything is sent. No CA, no names, no dates: the pin is the check.
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, Error, SignatureScheme, StreamOwned};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub(super) type Stream = StreamOwned<ClientConnection, TcpStream>;

#[derive(Debug)]
struct Pin {
    der: Vec<u8>,
    algs: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Pin {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, Error> {
        if end_entity.as_ref() == self.der.as_slice() { Ok(ServerCertVerified::assertion()) } else { Err(Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)) }
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General(String::from("TLS 1.2 is not spoken")))
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

/// `--tls`'s value: a directory, or `auto` (BITSOS_MCP_STORE, else ~/.config/bitsos-mcp; mcp-keys.mjs defaultStore
/// without a token file).
pub(super) fn store_of(tls: &str) -> Result<PathBuf, String> {
    if tls != "auto" {
        return Ok(PathBuf::from(tls));
    }
    if let Some(s) = crate::util::env_var("BITSOS_MCP_STORE").filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(s));
    }
    crate::util::env_var("HOME").map(|h| Path::new(&h).join(".config/bitsos-mcp")).ok_or_else(|| String::from("--tls auto: neither BITSOS_MCP_STORE nor HOME is set"))
}

/// pins/<host>.der: the host without a port, anything but letters, digits, `.` and `-` as `_`.
pub(super) fn pin_file(store: &Path, host: &str) -> PathBuf {
    let h = host.rsplit_once(':').filter(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())).map_or(host, |(h, _)| h);
    let name: String = h.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    store.join("pins").join(format!("{name}.der"))
}

/// The client side for `host` from the key store.
pub(super) fn config(store: &Path, host: &str) -> Result<Arc<ClientConfig>, String> {
    let read = |f: &Path, what: &str| std::fs::read(f).map_err(|e| format!("{what} {}: {e} (pair first: node host/mcp/pair.mjs)", f.display()));
    let pf = pin_file(store, host);
    let pin = read(&pf, &format!("the pinned key for {host}"))?;
    let cert = CertificateDer::from_pem_slice(&read(&store.join("client.crt"), "the client certificate")?).map_err(|e| format!("{}: {e:?}", store.join("client.crt").display()))?;
    let key = PrivateKeyDer::from_pem_slice(&read(&store.join("client.key"), "the client key")?).map_err(|e| format!("{}: {e:?}", store.join("client.key").display()))?;
    let p: Arc<CryptoProvider> = Arc::new(rustls::crypto::ring::default_provider());
    let algs = p.signature_verification_algorithms;
    let c = ClientConfig::builder_with_provider(p)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| format!("TLS 1.3: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pin { der: pin, algs }))
        .with_client_auth_cert(vec![cert], key)
        .map_err(|e| format!("the client key in {}: {e}", store.display()))?;
    Ok(Arc::new(c))
}

/// A connection whose handshake is done: a server with another key is refused here, before a request.
pub(super) fn connect(cfg: &Arc<ClientConfig>, host: &str, port: u16, read_timeout: Duration) -> Result<Stream, String> {
    let tcp = TcpStream::connect((host, port)).map_err(|e| format!("connect: {e}"))?;
    tcp.set_read_timeout(Some(read_timeout)).map_err(|e| e.to_string())?;
    let name = ServerName::try_from(host.to_string()).map_err(|e| format!("{host}: {e}"))?;
    let conn = ClientConnection::new(cfg.clone(), name).map_err(|e| format!("TLS: {e}"))?;
    let mut s = StreamOwned::new(conn, tcp);
    while s.conn.is_handshaking() {
        s.conn.complete_io(&mut s.sock).map_err(|e| format!("TLS handshake with {host}:{port}: {e}"))?;
    }
    Ok(s)
}

#[cfg(test)]
#[path = "tls_tests.rs"]
mod tests;

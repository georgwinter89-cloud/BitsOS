//! Two self-signed certificates like a FRITZ!Box makes, made once per test binary by the fake box's maker (bitscomp's
//! test against the real fritzd uses the same one).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub struct Pair {
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
}

fn make(dir: &Path, name: &str) -> Pair {
    let (cert, key) = fritz_fakebox::self_signed(dir, name);
    Pair { cert, key }
}

/// The box's certificate, and the one it makes later.
pub fn certs() -> &'static (Pair, Pair) {
    static C: OnceLock<(Pair, Pair)> = OnceLock::new();
    C.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fritz-certs-{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).unwrap();
        }
        std::fs::create_dir_all(&dir).unwrap();
        (make(&dir, "first"), make(&dir, "second"))
    })
}

/// The SHA-256 of a pair's certificate as fritzd shows it.
pub fn hash(p: &Pair) -> String {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject;
    let der = CertificateDer::pem_slice_iter(&p.cert).next().unwrap().unwrap();
    fritzd::error::hex(&httpc::pin::sha256(&der))
}

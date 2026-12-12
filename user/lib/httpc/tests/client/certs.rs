//! Test certificates made with the openssl command line once per test binary (as host/tests/ul/fetch_server.py
//! does): a CA, a server certificate it signed for `localhost` and 127.0.0.1, and an unrelated CA. httpd's tests use
//! this file too (`#[path]`), so there is one maker. No openssl is a failure with its reason, never a skip.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub struct Certs {
    /// The CA that signed the server certificate (PEM file).
    pub ca: PathBuf,
    /// A CA that signed nothing here.
    pub other_ca: PathBuf,
    pub chain_pem: Vec<u8>,
    pub key_pem: Vec<u8>,
}

fn openssl(dir: &Path, args: &[&str]) {
    let out = Command::new("openssl").current_dir(dir).args(args).output().unwrap_or_else(|e| panic!("the tests need the openssl command line: {e}"));
    assert!(out.status.success(), "openssl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn ca(dir: &Path, name: &str) {
    let key = format!("{name}.key");
    let pem = format!("{name}.pem");
    let subj = format!("/CN={name}");
    openssl(dir, &["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-keyout", &key, "-out", &pem, "-days", "3650", "-subj", &subj, "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign"]);
}

pub fn certs() -> &'static Certs {
    static C: OnceLock<Certs> = OnceLock::new();
    C.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("certs-{}", std::process::id()));
        // A folder left by an earlier run of the same pid is made anew.
        if dir.exists() {
            std::fs::remove_dir_all(&dir).unwrap();
        }
        std::fs::create_dir_all(&dir).unwrap();
        ca(&dir, "test-ca");
        ca(&dir, "other-ca");
        std::fs::write(dir.join("leaf.ext"), "subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n").unwrap();
        openssl(&dir, &["req", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-keyout", "leaf.key", "-out", "leaf.csr", "-subj", "/CN=localhost"]);
        openssl(&dir, &["x509", "-req", "-in", "leaf.csr", "-CA", "test-ca.pem", "-CAkey", "test-ca.key", "-set_serial", "2", "-out", "leaf.pem", "-days", "3650", "-extfile", "leaf.ext"]);
        Certs { ca: dir.join("test-ca.pem"), other_ca: dir.join("other-ca.pem"), chain_pem: std::fs::read(dir.join("leaf.pem")).unwrap(), key_pem: std::fs::read(dir.join("leaf.key")).unwrap() }
    })
}

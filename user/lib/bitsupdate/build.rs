//! The desk's public release key into the binary: `keys/release.pub` (src/keyfile.rs says its form), or the file
//! `BITSOS_UPDATE_PUBKEY_FILE` names (the QEMU scenario's test key). Only the word none builds without a key.
use std::io::Write;

#[path = "src/keyfile.rs"]
mod keyfile;

fn main() {
    println!("cargo:rerun-if-env-changed=BITSOS_UPDATE_PUBKEY_FILE");
    let path = std::env::var("BITSOS_UPDATE_PUBKEY_FILE").ok().filter(|p| !p.is_empty()).unwrap_or_else(|| String::from("keys/release.pub"));
    println!("cargo:rerun-if-changed={path}");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let key = match keyfile::parse(&text) {
        Ok(None) => String::from("None"),
        Ok(Some(k)) => format!("Some([{}])", k.map(|b| format!("0x{b:02x}")).join(", ")),
        Err(e) => panic!("{path}: {e}"),
    };
    let out = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("key.rs");
    let mut f = std::fs::File::create(out).expect("key.rs");
    writeln!(f, "pub const DESK_KEY: Option<[u8; 32]> = {key};").unwrap();
}

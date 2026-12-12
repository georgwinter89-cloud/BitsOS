//! fakebox: the fake FRITZ!Box of fritzd's tests as a program, for the scenario host/tests/ul/90-fritz.sh (QEMU's
//! gateway is the host, so the guest's fritzd reaches it as its box). Every action it serves is a line in
//! DIR/calls.log; DIR/ready says it listens.
//!
//!     cargo run -p fritzd --example fakebox -- DIR HTTP_ADDR HTTPS_ADDR CERT_PEM KEY_PEM USER PASSWORD TV_MAC TV_IP

use fritz_fakebox::{BoxState, Dev, FakeBox};
use std::path::PathBuf;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [dir, http, https, cert, key, user, pass, mac, ip] = &a[..] else {
        eprintln!("fakebox DIR HTTP_ADDR HTTPS_ADDR CERT_PEM KEY_PEM USER PASSWORD TV_MAC TV_IP");
        std::process::exit(2);
    };
    let read = |p: &str| std::fs::read(p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let dir = PathBuf::from(dir);
    let tv = Dev { name: "Fernseher".into(), mac: mac.clone(), ip: ip.clone(), active: true, disallow: false };
    let fake = FakeBox::start(
        http,
        https,
        &read(cert),
        &read(key),
        BoxState::new(user, pass, vec![tv]),
        Some(dir.join("calls.log")),
    );
    std::fs::write(dir.join("ready"), format!("{}\n", fake.http)).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    println!("fakebox: listening on {http} and {https}");
    loop {
        std::thread::park();
    }
}

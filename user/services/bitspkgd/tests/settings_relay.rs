//! The owner name `bitspkg` in settingsd is the program that registered first under it (A2). The service registers
//! the `pkg.*` keys at its start, so on BitsOS the name is /bin/bitspkgd's, and the command line's package keys must
//! come from that program too (`bitspkgd settings-line`, Settings::through), which passes only what bitspkg sends.

use bitspkg::clean::{SockDir, start_settingsd};
use bitspkg::hooks::Hook;
use bitspkg::manifest::Manifest;
use bitspkg::repo::sources;
use bitspkg::settings::Settings;
use settingsd::json::Json;
use std::path::{Path, PathBuf};

const PACKAGE: &str = r#"format = 1
name = "appsdemo"
version = "1"
en = "relay fixture"

[[setting]]
key = "app.appsdemo.note"
type = "text"
max_bytes = 100
default = "x"
de = "Notiz"
en = "Note"
"#;

fn known(s: &Settings, key: &str) -> bool {
    s.request(&Json::obj().with("op", "describe").with("key", key)).unwrap().is_ok()
}

fn wipe() -> Json {
    Json::obj().with("op", "unregister").with("owner", "bitspkg").with("prefix", "").with("forget", true)
}

/// proves: after the service's program took the owner name bitspkg, the command line's registrations reach
/// settingsd through `bitspkgd settings-line` while the same registration sent by another program is refused as
/// not the owner (pk/50's "unknown_key" after `bitspkg install` on BitsOS), and that the relay passes no more:
/// removing every key under the name (which would release it to the next program) is refused and the name stays
/// the service's, and a package's keys pass only for root (this test runs as uid 1000, pk/50 runs root's path).
#[test]
fn the_relay_registers_as_the_service_and_cannot_release_its_name() {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bitspkgd").join("relay");
    let _ = std::fs::remove_dir_all(&d);
    let run = SockDir::new().unwrap();
    let sock = run.join("s.sock");
    start_settingsd(&d, &sock).unwrap();
    let service = Settings::through(sock.clone(), PathBuf::from(env!("CARGO_BIN_EXE_bitspkgd")));
    sources::from_settings(&service).unwrap();
    let mine = Settings::new(sock.clone());
    assert!(known(&mine, "pkg.cpu_level"), "registered through the service's program");
    let e = mine.register(&sources::keys(&[])).expect_err("this test's program is not the owner name's");
    assert!(e.contains("not_owner"), "{e}");
    let m = Manifest::from_text(PACKAGE).unwrap();
    let e = mine.install(&m).expect_err("this test's program is not the owner name's");
    assert!(e.contains("not_owner"), "{e}");

    let e = service.request(&wipe()).expect_err("the relay refuses to remove every key");
    assert!(e.contains("not under app.<package>."), "{e}");
    assert!(known(&mine, "pkg.cpu_level"), "nothing was removed");
    let e = mine.register(&sources::keys(&[])).expect_err("the name is still the service's");
    assert!(e.contains("not_owner"), "{e}");

    if usys::getuid() == Ok(0) {
        service.install(&m).unwrap();
        assert!(known(&mine, "app.appsdemo.note"), "registered through the service's program");
        service.remove("appsdemo", std::slice::from_ref(&m), false).unwrap();
    } else {
        let e = service.install(&m).expect_err("a package's keys are root's");
        assert!(e.contains("root's"), "{e}");
    }
    assert!(!known(&mine, "app.appsdemo.note"));
}

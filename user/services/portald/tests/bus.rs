//! The session bus and the portal on it, on the host: the other portals answer an error at once, the version and
//! the introspection, who may own names, the socket's rights and place, and the portal on a bus that runs already
//! (Steam's case, `serve --on`).

mod common;
use common::*;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use zbus::Variant;

fn client(addr: &str, flow: &str) -> Vec<serde_json::Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_portald-client")).arg(addr).arg(flow).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "portald-client {flow}: {text}{}", String::from_utf8_lossy(&out.stderr));
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// Settings, OpenURI, Print, ProxyResolver, NetworkMonitor, the host Registry and the a11y bus answer an error at
/// once, and the portal goes on serving after them.
#[test]
fn other_portals_answer_unknown_at_once() {
    let rig = Rig::new(&[r#"json:{"response":1}"#]);
    let started = Instant::now();
    let lines = client(&rig.address(), "unknown");
    let ui = "org.freedesktop.DBus.Error.UnknownInterface";
    let want = [
        ("Settings.ReadAll", ui),
        ("Settings.Read", ui),
        ("OpenURI.OpenURI", ui),
        ("Print.PreparePrint", ui),
        ("ProxyResolver.Lookup", ui),
        ("NetworkMonitor.GetAvailable", ui),
        ("Registry.Register", ui),
        ("Properties.Get(Settings)", ui),
        ("FileChooser.Nonsense", "org.freedesktop.DBus.Error.UnknownMethod"),
        ("org.a11y.Bus.GetAddress", "org.freedesktop.DBus.Error.ServiceUnknown"),
    ];
    for (l, (call, err)) in lines.iter().zip(want) {
        assert_eq!(l["call"], call);
        let got = l["error"].as_str().unwrap_or("none");
        assert!(got.contains(err), "{call}: {got}");
    }
    assert_eq!(lines.len(), want.len() + 1, "{lines:?}");
    // Nothing waited for an answer that never comes (D-Bus's own call timeout is 25 s).
    assert!(started.elapsed() < Duration::from_secs(5), "the unknown calls took {:?}", started.elapsed());
    block(async {
        let c = rig.conn().await;
        let mut s = responses(&c).await;
        ask(&c, "OpenFile", "", Opts::new()).await.expect("the portal still serves");
        assert_eq!(response(&mut s).await.1, 1);
    });
}

/// The version property is 4 and Introspect names the three methods, the property and the Request's signal.
#[test]
fn version_four_and_introspection() {
    let rig = Rig::new(&["hang"]);
    block(async {
        let c = rig.conn().await;
        let m = c.call_method(Some(NAME), PATH, Some("org.freedesktop.DBus.Properties"), "Get", &(FC, "version")).await.unwrap();
        let v: zbus::OwnedVariant = m.body().deserialize().unwrap();
        assert_eq!(u32::try_from(v).unwrap(), 4);
        let m = c.call_method(Some(NAME), PATH, Some("org.freedesktop.DBus.Introspectable"), "Introspect", &()).await.unwrap();
        let xml: String = m.body().deserialize().unwrap();
        for want in ["org.freedesktop.portal.FileChooser", "\"OpenFile\"", "\"SaveFile\"", "\"SaveFiles\"", "name=\"version\" type=\"u\" access=\"read\""] {
            assert!(xml.contains(want), "{want} not in {xml}");
        }
        let o: Opts = [("handle_token", Variant::from("intro"))].into_iter().collect();
        let h = ask(&c, "OpenFile", "", o).await.unwrap();
        rig.fake.request();
        let m = c.call_method(Some(NAME), h.as_str(), Some("org.freedesktop.DBus.Introspectable"), "Introspect", &()).await.unwrap();
        let xml: String = m.body().deserialize().unwrap();
        assert!(xml.contains("org.freedesktop.portal.Request") && xml.contains("\"Close\"") && xml.contains("<signal name=\"Response\""), "{xml}");
    });
}

/// Programs may own no name; the portal's name stays portald's, also against REPLACE_EXISTING.
#[test]
fn nothing_else_is_owned_and_the_portal_name_stays() {
    let rig = Rig::new(&["hang"]);
    let lines = client(&rig.address(), "own");
    assert!(lines[0]["error"].as_str().unwrap().contains("AccessDenied"), "{}", lines[0]);
    assert_eq!(lines[1]["reply"], "Exists", "{}", lines[1]);
    assert_ne!(lines[2]["owner"], lines[2]["me"], "{}", lines[2]);
}

/// The bus socket is 0600 in a 0700 folder portald made, no temporary socket stays, a second portald is refused
/// and a stale socket of an earlier run is replaced, its temporary one cleared.
#[test]
fn the_socket_its_rights_and_a_second_portald() {
    let rig = Rig::new(&["hang"]);
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode(&rig.bus), 0o600);
    assert_eq!(mode(rig.bus.parent().unwrap()), 0o700);
    let left: Vec<_> = std::fs::read_dir(rig.bus.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["bus"], "only the bus socket");
    let second = Command::new(env!("CARGO_BIN_EXE_portald")).args(["serve", "--bus"]).arg(&rig.bus).arg("--desk").arg(rig.dir.join("desk")).stderr(Stdio::piped()).output().unwrap();
    let said = String::from_utf8_lossy(&second.stderr);
    assert!(!second.status.success() && said.contains("answers already: another portald runs"), "{said}");
    let stale = scratch().join("bus");
    drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
    // A run killed before its rename left its temporary socket: the next run clears it too.
    drop(std::os::unix::net::UnixListener::bind(stale.with_file_name(".bus.new")).unwrap());
    let p = Kill(Command::new(env!("CARGO_BIN_EXE_portald")).args(["serve", "--bus"]).arg(&stale).arg("--desk").arg(rig.dir.join("desk")).spawn().unwrap());
    wait_for("the bus in place of the stale socket", || std::os::unix::net::UnixStream::connect(&stale).is_ok());
    let left: Vec<_> = std::fs::read_dir(stale.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["bus"], "the stale sockets are gone, only the new bus is there");
    drop(p);
    std::fs::remove_dir_all(stale.parent().unwrap()).unwrap();
}

/// `serve --on` puts the portal on a bus that runs already (Steam's dbus-daemon on V2; a bare busd here).
#[test]
fn the_portal_on_a_bus_that_runs_already() {
    let rig = Rig::new(&[r#"json:{"response":0,"uris":["file:///steam/game.exe"]}"#]);
    let path = scratch().join("other");
    let addr = format!("unix:path={}", path.display());
    let a2 = addr.clone();
    std::thread::spawn(move || {
        zruntime::block_on(async {
            let mut bus = busd::bus::Bus::for_address(Some(&a2)).await.expect("a bare bus");
            bus.run().await.expect("the bare bus runs");
        })
    });
    wait_for("the bare bus", || path.exists());
    let on = Kill(Command::new(env!("CARGO_BIN_EXE_portald")).args(["serve", "--on", &addr, "--desk"]).arg(rig.dir.join("desk")).spawn().unwrap());
    let has = || block(async { zbus::fdo::DBusProxy::new(&zbus::connection::Builder::address(addr.as_str()).build().await.unwrap()).await.unwrap().name_has_owner(NAME.try_into().unwrap()).await.unwrap() });
    wait_for("the portal's name on the other bus", has);
    let out = Command::new(env!("CARGO_BIN_EXE_portald-client")).arg(&addr).arg("chromium").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("file:///steam/game.exe"), "{text}");
    assert_eq!(rig.fake.request()["method"], "open_file");
    drop(on);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

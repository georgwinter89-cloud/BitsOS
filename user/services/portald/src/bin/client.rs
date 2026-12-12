//! portald-client: a program that asks the portal, for the tests (host and QEMU). It prints one JSON line per
//! step. Flows:
//!   chromium [PARENT]  Chromium's order: NameHasOwner, the version, a match on the predicted Request path, then
//!                      OpenFile with Chromium's options; waits for the Response
//!   save [FOLDER NAME] SaveFile with a name and a folder (by default one that is no UTF-8); waits for the Response
//!   close              OpenFile, then Close on its Request; waits a second for a Response that must not come
//!   unknown            the other portals Brave and GTK ask for: each must answer an error at once
//!   own                tries to own names on the bus
#![forbid(unsafe_code)]

use futures_util::StreamExt;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, Variant};

const NAME: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const FC: &str = "org.freedesktop.portal.FileChooser";
const REQ: &str = "org.freedesktop.portal.Request";

type R<T> = Result<T, String>;

fn say(v: Value) {
    println!("{v}");
}

fn err_name(e: &zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(n, _, _) => n.to_string(),
        zbus::Error::FDO(f) => format!("fdo:{f}"),
        other => format!("other:{other}"),
    }
}

async fn call<B>(c: &Connection, path: &str, iface: &str, method: &str, body: &B) -> zbus::Result<zbus::Message>
where
    B: zbus::export::serde::ser::Serialize + zbus::DynamicType,
{
    c.call_method(Some(NAME), path, Some(iface), method, body).await
}

/// Waits for the Response on `path`, at most `wait`; None: none came.
async fn response(stream: &mut MessageStream, wait: Duration) -> R<Option<(u32, HashMap<String, OwnedVariant>)>> {
    let rt = zruntime::SharedRuntime::current().map_err(|e| e.to_string())?;
    match rt.timeout(wait, stream.next()).await {
        Err(_) => Ok(None),
        Ok(None) => Err("the bus connection ended".into()),
        Ok(Some(m)) => {
            let m = m.map_err(|e| e.to_string())?;
            m.body().deserialize::<(u32, HashMap<String, OwnedVariant>)>().map(Some).map_err(|e| format!("Response's body: {e}"))
        }
    }
}

fn results_json(r: &HashMap<String, OwnedVariant>) -> Value {
    let uris: Vec<String> = r.get("uris").and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok()).unwrap_or_default();
    let mut keys: Vec<&String> = r.keys().collect();
    keys.sort();
    json!({"uris": uris, "keys": keys})
}

async fn subscribe(c: &Connection, token: &str) -> R<(String, MessageStream)> {
    let me = c.unique_name().ok_or("no unique name")?.trim_start_matches(':').replace('.', "_");
    let predicted = format!("{PATH}/request/{me}/{token}");
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(REQ)
        .member("Response")
        .path(predicted.clone())
        .build()
        .map_err(|e| e.to_string())?;
    let s = MessageStream::for_match_rule(rule, c, None).await.map_err(|e| format!("AddMatch: {e}"))?;
    Ok((predicted, s))
}

async fn chromium(c: &Connection, parent: &str) -> R<()> {
    let dbus = zbus::fdo::DBusProxy::new(c).await.map_err(|e| e.to_string())?;
    let has = dbus.name_has_owner(NAME.try_into().map_err(|e: zbus::Error| e.to_string())?).await.map_err(|e| e.to_string())?;
    let props = zbus::fdo::PropertiesProxy::builder(c).destination(NAME).path(PATH).build().await.map_err(|e| e.to_string())?;
    let v = props.get(FC.try_into().map_err(|e: zbus::Error| e.to_string())?, "version").await.map_err(|e| e.to_string())?;
    let version = u32::try_from(v).map_err(|e| e.to_string())?;
    let (predicted, mut stream) = subscribe(c, "chromium1").await?;
    let filters = vec![("Bilder".to_string(), vec![(0u32, "*.[pP][nN][gG]".to_string())])];
    let mut o: HashMap<&str, Variant<'_>> = HashMap::new();
    o.insert("handle_token", Variant::from("chromium1"));
    o.insert("multiple", Variant::from(true));
    o.insert("current_folder", Variant::from(b"/tmp\0".to_vec()));
    o.insert("filters", Variant::from(filters.clone()));
    o.insert("current_filter", Variant::from(filters[0].clone()));
    o.insert("modal", Variant::from(true));
    let reply = call(c, PATH, FC, "OpenFile", &(parent, "Datei öffnen", o)).await.map_err(|e| format!("OpenFile: {e}"))?;
    let handle: OwnedObjectPath = reply.body().deserialize().map_err(|e| e.to_string())?;
    say(json!({"step": "open", "has_owner": has, "version": version, "handle": handle.as_str(), "as_predicted": handle.as_str() == predicted}));
    match response(&mut stream, Duration::from_secs(60)).await? {
        Some((code, r)) => say(json!({"step": "response", "code": code, "results": results_json(&r)})),
        None => say(json!({"step": "response", "code": null})),
    }
    Ok(())
}

/// `rest` is FOLDER NAME (bitscomp's end-to-end test: a folder that exists on the host) or nothing.
async fn save(c: &Connection, rest: &[String]) -> R<()> {
    let (folder, name) = match rest {
        [] => (b"/data/home/1000/\xffordner".to_vec(), "Brief.odt"),
        [f, n] => (f.as_bytes().to_vec(), n.as_str()),
        _ => return Err("save takes FOLDER NAME or nothing".into()),
    };
    let (_, mut stream) = subscribe(c, "save1").await?;
    let mut o: HashMap<&str, Variant<'_>> = HashMap::new();
    o.insert("handle_token", Variant::from("save1"));
    o.insert("current_name", Variant::from(name));
    o.insert("current_folder", Variant::from([folder, vec![0]].concat()));
    call(c, PATH, FC, "SaveFile", &("", "Speichern unter", o)).await.map_err(|e| format!("SaveFile: {e}"))?;
    match response(&mut stream, Duration::from_secs(60)).await? {
        Some((code, r)) => say(json!({"step": "response", "code": code, "results": results_json(&r)})),
        None => say(json!({"step": "response", "code": null})),
    }
    Ok(())
}

async fn close(c: &Connection) -> R<()> {
    let (predicted, mut stream) = subscribe(c, "close1").await?;
    let mut o: HashMap<&str, Variant<'_>> = HashMap::new();
    o.insert("handle_token", Variant::from("close1"));
    call(c, PATH, FC, "OpenFile", &("", "Öffnen", o)).await.map_err(|e| format!("OpenFile: {e}"))?;
    // The dialog has the request before it is closed (the fake says so on its side).
    zruntime::SharedRuntime::current().map_err(|e| e.to_string())?.sleep(Duration::from_millis(500)).await;
    call(c, &predicted, REQ, "Close", &()).await.map_err(|e| format!("Close: {e}"))?;
    let late = response(&mut stream, Duration::from_secs(1)).await?;
    say(json!({"step": "closed", "response_after_close": late.map(|(c, _)| c)}));
    Ok(())
}

/// Times one call that must fail at once and says its error.
async fn one(name: &str, r: impl std::future::Future<Output = zbus::Result<zbus::Message>>) {
    let t = Instant::now();
    let error = r.await.err().map(|e| err_name(&e));
    say(json!({"step": "unknown", "call": name, "error": error, "ms": t.elapsed().as_millis() as u64}));
}

async fn unknown(c: &Connection) -> R<()> {
    let empty: HashMap<&str, Variant<'_>> = HashMap::new();
    let start = Instant::now();
    one("Settings.ReadAll", call(c, PATH, "org.freedesktop.portal.Settings", "ReadAll", &(vec!["org.freedesktop.appearance"],))).await;
    one("Settings.Read", call(c, PATH, "org.freedesktop.portal.Settings", "Read", &("org.freedesktop.appearance", "color-scheme"))).await;
    one("OpenURI.OpenURI", call(c, PATH, "org.freedesktop.portal.OpenURI", "OpenURI", &("", "https://example.org", &empty))).await;
    one("Print.PreparePrint", call(c, PATH, "org.freedesktop.portal.Print", "PreparePrint", &("", "Drucken", &empty, &empty, &empty))).await;
    one("ProxyResolver.Lookup", call(c, PATH, "org.freedesktop.portal.ProxyResolver", "Lookup", &("https://example.org",))).await;
    one("NetworkMonitor.GetAvailable", call(c, PATH, "org.freedesktop.portal.NetworkMonitor", "GetAvailable", &())).await;
    one("Registry.Register", call(c, PATH, "org.freedesktop.host.portal.Registry", "Register", &("brave-browser", &empty))).await;
    one("Properties.Get(Settings)", call(c, PATH, "org.freedesktop.DBus.Properties", "Get", &("org.freedesktop.portal.Settings", "version"))).await;
    one("FileChooser.Nonsense", call(c, PATH, FC, "Nonsense", &())).await;
    one("org.a11y.Bus.GetAddress", c.call_method(Some("org.a11y.Bus"), "/org/a11y/bus", Some("org.a11y.Bus"), "GetAddress", &())).await;
    say(json!({"step": "unknown_done", "ms": start.elapsed().as_millis() as u64}));
    Ok(())
}

async fn own(c: &Connection) -> R<()> {
    let dbus = zbus::fdo::DBusProxy::new(c).await.map_err(|e| e.to_string())?;
    for name in ["org.mpris.MediaPlayer2.brave", NAME] {
        let wk = zbus::names::WellKnownName::try_from(name).map_err(|e| e.to_string())?;
        let r = dbus.request_name(wk, zbus::fdo::RequestNameFlags::REPLACE_EXISTING | zbus::fdo::RequestNameFlags::DO_NOT_QUEUE).await;
        let (reply, error) = match r {
            Ok(r) => (Some(format!("{r:?}")), None),
            Err(e) => (None, Some(e.to_string())),
        };
        say(json!({"step": "own", "name": name, "reply": reply, "error": error}));
    }
    let owner = dbus.get_name_owner(NAME.try_into().map_err(|e: zbus::Error| e.to_string())?).await.map_err(|e| e.to_string())?;
    say(json!({"step": "owner", "name": NAME, "owner": owner.as_str(), "me": c.unique_name().map(|n| n.to_string())}));
    Ok(())
}

async fn run(addr: &str, flow: &str, rest: &[String]) -> R<()> {
    let c = zbus::connection::Builder::address(addr).build().await.map_err(|e| format!("connecting to {addr}: {}", err_name(&e)))?;
    match flow {
        "chromium" => chromium(&c, rest.first().map_or("", String::as_str)).await,
        "save" => save(&c, rest).await,
        "close" => close(&c).await,
        "unknown" => unknown(&c).await,
        "own" => own(&c).await,
        _ => Err(format!("no flow {flow}")),
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [addr, flow, rest @ ..] = a.as_slice() else {
        eprintln!("usage: portald-client ADDRESS chromium [PARENT] | save [FOLDER NAME] | close | unknown | own");
        std::process::exit(2);
    };
    if let Err(e) = zruntime::block_on(run(addr, flow, rest)) {
        say(json!({"step": "error", "error": e}));
        std::process::exit(1);
    }
}

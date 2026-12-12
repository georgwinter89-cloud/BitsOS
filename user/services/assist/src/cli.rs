//! The command line: the chat, `--once`, `serve` (the service of both views), `--providers`, and `--test`, which
//! the settings page "KI" (CL-5) runs too. Providers are set up on that page alone (RV-4).

use crate::config;
use crate::json::Json;
use crate::settings::{self, Settings, Socket};
use crate::term::sys;
use crate::tools::ToolSource;
use crate::tools::both::Tools;
use crate::tools::local::{self, Place};
use crate::tools::settings::SettingsTools;
use crate::mcp::{self, End, Named, Opts, gate::Gate};
use crate::term::wrap;
use crate::{chat, de, limits, once, probe, serve};

fn providers(s: &dyn Settings) -> i32 {
    let cfg = match config::load(s) {
        Ok(c) => c,
        Err(e) => return unreachable(&e),
    };
    if cfg.ids.is_empty() {
        print!("{}", de::howto());
        return 0;
    }
    println!("Eingerichtete Anbieter (ai.providers): {}", cfg.ids.join(", "));
    for id in &cfg.ids {
        let e = cfg.entries.get(id).cloned().unwrap_or_default();
        // Only whether a key is set; its value is not even fetched here.
        // settingsd not answering shows as no key, said on stderr (this list's own way).
        let asked = s.request(&Json::obj().with("op", "get").with("key", format!("ai.provider.{id}.key")));
        let has_key = asked.map_err(|e| eprintln!("assist: ai.provider.{id}.key: {e}")).ok().and_then(|a| a.get("changed").and_then(Json::as_bool)) == Some(true);
        let place = match e.place.as_str() {
            "cloud" => "Cloud",
            "local" => "lokal",
            _ => "Ort fehlt",
        };
        let or = |v: &str, missing: &str| if v.is_empty() || v == "unset" { missing.to_string() } else { v.to_string() };
        println!(
            "  {id}: {} · {place} · {} · Modell {} · Schlüssel {}",
            or(&e.kind, "Art fehlt"),
            or(&e.address, "Adresse fehlt"),
            or(&e.model, if e.kind == "program" { "nicht genannt" } else { "fehlt" }),
            if has_key { "gesetzt" } else { "nicht gesetzt" }
        );
        if let Err(missing) = cfg.provider(id) {
            println!("      {missing}");
        }
    }
    let or_none = |v: &str| if v.is_empty() { "keiner".to_string() } else { v.to_string() };
    println!("Gespräch (ai.role.chat): {} · Ersatz (ai.role.chat_fallback): {} · Nur lokal (ai.local_only): {}", or_none(&cfg.chat), or_none(&cfg.fallback.join(", ")), if cfg.local_only { "an" } else { "aus" });
    0
}

fn unreachable(e: &settings::Refused) -> i32 {
    eprintln!("assist: Die Einstellungen sind nicht erreichbar ({e}). Läuft settingsd?");
    1
}

/// `assist --mcp`: stdout carries the protocol and nothing else; what a person should know goes to stderr,
/// which a client keeps as this server's log.
fn serve_mcp(settings: &dyn Settings, tools: &dyn ToolSource, read_only: bool, bell: Option<&str>) -> i32 {
    let bell = bell.map(mcp::bell::Bell::at);
    let owner = bell.as_ref().map(|d| d as &dyn mcp::gate::Owner);
    let (note, log) = tools.greeting();
    for line in [note, log].into_iter().flatten() {
        eprintln!("assist --mcp: {}", wrap::clean(&line));
    }
    match mcp::serve(std::io::stdin(), std::io::stdout(), &Gate { settings, tools, read_only, owner }, &Opts::new(read_only)) {
        Ok(End::Closed) => 0,
        Ok(End::Stuck) => {
            eprintln!("assist --mcp: Das andere Programm nimmt die Antworten nicht ab. Beendet.");
            1
        }
        Err(e) => {
            eprintln!("assist --mcp: {e}");
            1
        }
    }
}

pub fn main(args: &[String]) -> i32 {
    let mut socket = None;
    let mut log = None;
    let mut bell = None;
    let mut rest: Vec<&str> = Vec::new();
    let mut it = args.iter().map(String::as_str);
    while let Some(a) = it.next() {
        match a {
            "--socket" => socket = it.next(),
            "--log" => log = it.next(),
            "--bell" => bell = it.next(),
            other => rest.push(other),
        }
    }
    let budget = limits::budget();
    let sock = Socket::new(socket, budget);
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let with_machine = |settings| {
        let place = local::place(socket.is_some() || env("SETTINGS_SOCKET").is_some(), env("SSL_CERT_FILE").is_some(), env("TOOLS_SOCKET").map(Into::into));
        // Before the first word to the door: it admits this program only with its memory closed.
        if place == Place::Door {
            sys::close_memory();
        }
        Tools::start(settings, place, budget)
    };
    match rest.as_slice() {
        [] => {
            let log = match log.map(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).map_err(|e| (p, e))) {
                None => None,
                Some(Ok(f)) => Some(f),
                Some(Err((p, e))) => {
                    eprintln!("assist: {p}: {e}");
                    return 2;
                }
            };
            chat::run(&sock, &with_machine(&sock).with_native("console"), budget, log)
        }
        ["--once", more @ ..] => once::run(&sock, &with_machine(&sock).with_native("console"), budget, more),
        ["--test", id] => {
            // The settings come out of the test's one wait as well.
            let until = std::time::Instant::now() + probe::PATIENCE;
            let sock = Socket::new(socket, budget).until(until);
            probe::run(&sock, &SettingsTools { settings: &sock }, budget, id, until)
        }
        ["--mcp", more @ ..] | [more @ .., "--mcp"] if matches!(more, [] | ["--read-only"]) => {
            let named = Named(&sock);
            serve_mcp(&named, &with_machine(&named), !more.is_empty(), bell)
        }
        ["--ask"] if bell.is_some() => mcp::bell::relay(bell.expect("the arm's guard")),
        ["--call", "--tool-socket", path] => mcp::bell::call_relay(path),
        ["serve", more @ ..] if matches!(more, [] | ["--listen", _]) => {
            let place = local::place(socket.is_some() || env("SETTINGS_SOCKET").is_some(), env("SSL_CERT_FILE").is_some(), env("TOOLS_SOCKET").map(Into::into));
            serve::main(std::sync::Arc::new(Socket::new(socket, budget)), place, more.get(1).copied())
        }
        ["--providers"] => providers(&sock),
        // RV-4: the AI's settings are Georg's on the page „KI“ alone; settingsd refuses this program.
        ["--add" | "--key", _] => {
            eprintln!("assist: Anbieter und Schlüssel richtest du in den Einstellungen auf der Seite „KI“ ein. {}", settingsd::rules::ONLY_YOU);
            2
        }
        ["--help" | "-h"] => {
            print!("{}", de::USAGE);
            0
        }
        _ => {
            eprint!("{}", de::USAGE);
            2
        }
    }
}

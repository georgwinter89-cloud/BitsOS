//! permd (PM-3, `lib.rs` says what it is): the start, its threads and the ask loop.

use bitsinstall::confirm;
use bitsinstall::console::{self, Fallback};
use bitsinstall::console_tty::TextConsole;
use bitsinstall::decide::Confirmer;
use bitsinstall::hub::{Hub, unix_now};
use bitsinstall::log;
use bitspkg::settings::Settings;
use permd::asks::{self, Act, Ask};
use permd::core::Permd;
use permd::kernel::{Listener, NODE, Node};
use permd::programs::Programs;
use permd::{control, mcp};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::exit;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Instant;

const SETTINGS: &str = "/run/bitsos/settings.sock";

fn fail(why: &str) -> ! {
    log::warn(why);
    exit(1)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--version") {
        println!("permd {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args != ["serve"] {
        eprintln!("usage: permd serve | permd --version");
        exit(2);
    }
    if !log::open_as("permd") {
        eprintln!("permd: the kernel log cannot be written; its lines go to stderr");
    }
    // The node lets only the boot's /bin/permd as root in: two sessions, one for commands, one for the asks.
    let kernel = Node::new(Node::open(NODE).unwrap_or_else(|e| fail(&format!("{e}: only the boot's /bin/permd as root opens it"))));
    let mut asks = Listener::new(Node::open(NODE).unwrap_or_else(|e| fail(&e))).unwrap_or_else(|e| fail(&e));
    let p = Arc::new(Permd::new(Box::new(kernel), Box::new(Settings::new(SETTINGS.into())), Programs::new("/".into())));
    p.start().unwrap_or_else(|e| fail(&e));
    log::info(&format!("the default for foreign programs is in the kernel: {}", permd::keys::DEFAULT.trim_end().replace('\n', "; ")));
    control::serve(p.clone(), listen(permd::SOCKET, 0o600)).unwrap_or_else(|e| fail(&format!("control thread: {e}")));
    // Georg is asked as the installer asks: bitscomp's dialog when it is connected here, else the text console.
    let hub = Hub::for_perm(bitsinstall::peer_check(&bitsinstall::CONFIRMERS), unix_now, bitsinstall::auth::on_stick());
    hub.serve(listen(confirm::PERM_SOCKET, 0o666)).unwrap_or_else(|e| fail(&format!("confirmer thread: {e}")));
    let base = Instant::now();
    let asker: Arc<dyn Confirmer + Send + Sync> = Arc::new(Fallback::new(hub, Some(Box::new(TextConsole::new())), Box::new(move || base.elapsed()), Box::new(std::thread::sleep), Box::new(console::random)));
    let w = p.clone();
    if let Err(e) = std::thread::Builder::new().name("permd-watch".into()).spawn(move || watch(&w)) {
        fail(&format!("watch thread: {e}"));
    }
    if let Err(e) = mcp::spawn(p.clone()) {
        log::warn(&format!("mcp thread: {e}; Claude cannot read the rules"));
    }
    // As many asks as the kernel's queue for permd holds: past it the line reader waits, and the kernel drops
    // and counts what does not fit.
    let (tx, rx) = sync_channel::<(Ask, Instant)>(uapi::pm::ASKS_MAX);
    let q = p.clone();
    if let Err(e) = std::thread::Builder::new().name("permd-ask".into()).spawn(move || ask_loop(&q, &*asker, &rx)) {
        fail(&format!("ask thread: {e}"));
    }
    log::info(&format!("serving: asks from {NODE}, control on {}, confirmer on {}", permd::SOCKET, confirm::PERM_SOCKET));
    loop {
        let line = asks.next_line().unwrap_or_else(|e| fail(&e));
        match asks::parse(&line) {
            Some(a) => {
                if tx.send((a, Instant::now())).is_err() {
                    fail("the ask thread ended");
                }
            }
            None => log::warn(&format!("an ask line not understood: {line:?}")),
        }
    }
}

/// A socket at `path` with `mode` (the old one replaced); one that cannot be bound ends the start.
fn listen(path: &str, mode: u32) -> UnixListener {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn(&format!("{path}: the old socket stays: {e}"));
    }
    let l = UnixListener::bind(path).unwrap_or_else(|e| fail(&format!("{path}: {e}")));
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap_or_else(|e| fail(&format!("{path}: chmod: {e}")));
    l
}

/// One question at a time (one dialog on the screen); each answer to the kernel, „immer“ and „nie“ kept first.
fn ask_loop(p: &Permd, c: &dyn Confirmer, rx: &Receiver<(Ask, Instant)>) {
    for (a, got) in rx {
        let Some(name) = p.programs.name_of(a.program) else {
            log::info(&format!("ask {}: program {} is no installed package; nobody is asked, its deadline decides", a.id, a.program));
            continue;
        };
        let Act::Answer { allow, keep } = asks::ask_georg(c, &a, &name, got) else { continue };
        if keep && let Err(e) = p.keep(&name, &a.rule, allow) {
            log::warn(&format!("ask {}: the answer is not kept: {e}", a.id));
        }
        if let Err(e) = p.kernel.answer(a.id, allow) {
            log::info(&format!("ask {}: the kernel took no answer: {e}", a.id));
        }
    }
}

/// Keeps a watch on `perm.` at settingsd: every program's keys registered and handed on at each (re)connect
/// (settingsd forgets registrations when it restarts), then every change.
fn watch(p: &Permd) -> ! {
    permd::keep_trying("watch", || match UnixStream::connect(SETTINGS) {
        Err(e) => (format!("settingsd not reachable: {e}"), false),
        Ok(s) => {
            let failed = p.install_all();
            log::info(&format!("settingsd is there: every program's keys registered and handed to the kernel ({failed} failed)"));
            (follow(p, s), true)
        }
    })
}

/// The watch's lines until it ends; why it ended.
fn follow(p: &Permd, s: UnixStream) -> String {
    let mut w = match s.try_clone() {
        Ok(w) => w,
        Err(e) => return format!("watch: {e}"),
    };
    if let Err(e) = writeln!(w, "{}", settingsd::json::Json::obj().with("op", "watch").with("prefix", "perm.").to_text()) {
        return format!("watch: {e}");
    }
    for line in BufReader::new(s).lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => return format!("watch ended: {e}"),
        };
        let Ok(j) = settingsd::json::parse(&line) else {
            log::warn(&format!("watch: a line not understood: {line:?}"));
            continue;
        };
        match j.str("event") {
            Some("lagged") => p.sync_all(),
            Some(_) => p.changed(j.str("key").unwrap_or("")),
            None if j.get("ok").and_then(settingsd::json::Json::as_bool) == Some(false) => return format!("watch refused: {line}"),
            None => {}
        }
    }
    String::from("settingsd closed the watch")
}

//! portald: the person's session bus and the file dialog's portal (lib.rs says what it is).
#![forbid(unsafe_code)]

use portald::serve::{self, Place};
use std::path::PathBuf;

const USAGE: &str = "usage:
  portald serve [--bus PATH | --on ADDRESS] [--desk SOCKET]
      the session bus at PATH (default $XDG_RUNTIME_DIR/session/bus) with the FileChooser portal on it, or the portal
      on the bus at ADDRESS (Steam's own); the dialogs go to bitscomp at SOCKET
      (default $XDG_RUNTIME_DIR/wayland-bits-0.dialog)";

fn take(args: &mut Vec<String>, flag: &str) -> Option<String> {
    let i = args.iter().position(|a| a == flag)?;
    args.remove(i);
    (i < args.len()).then(|| args.remove(i))
}

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(|| PathBuf::from(format!("/run/user/{}", rustix::process::getuid().as_raw())), PathBuf::from)
}

/// The session bus's place in the runtime folder (not `bus`: Steam's launcher removes that name for its own).
fn default_bus() -> PathBuf {
    runtime_dir().join("session/bus")
}

fn main() {
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    let cmd = if a.is_empty() { String::new() } else { a.remove(0) };
    match cmd.as_str() {
        "serve" => {
            let place = match (take(&mut a, "--bus"), take(&mut a, "--on")) {
                (Some(_), Some(_)) => usage(),
                (None, Some(addr)) => Place::On(addr),
                (bus, None) => Place::Own(bus.map_or_else(default_bus, PathBuf::from)),
            };
            let desk = take(&mut a, "--desk").map_or_else(|| portald::desk::default_socket(&runtime_dir()), PathBuf::from);
            if !a.is_empty() {
                usage();
            }
            let ev = svcevents::Events::system("portald");
            if let Err(e) = serve::run(serve::Opts { place, desk, ev }) {
                eprintln!("portald: {e}");
                std::process::exit(1);
            }
        }
        _ => usage(),
    }
}

//! SELFOPT-1: bitscomp starts the nightly benchmark runner `/bin/bitsbench serve` once per session, as the
//! session's uid 1000 (it starts programs into this desktop and reads its `ctl idle`), on a thread of its own, the
//! way `sofa_music_serve` keeps the music player: exit 1 is another runner (not restarted), any other end restarts
//! after a wait that doubles up to a minute. Whether it measures anything is its own business (settings key
//! `leistung.nachts`, on by default); idle it only looks once a minute.
//! FP-1: the keeper is shared: a program window's service (`X-BitsOS-Serve`, pwin/serve.rs) is kept the same way.
//! Only the session's uid 1000 starts one, and a kept service ends with bitscomp (a bitscomp started again in the
//! same boot finds none of the old ones beside its own).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::sofa_music_serve::{next_wait, restart};

pub const EXE: &str = "/bin/bitsbench";

/// The runner's program: `/bin/bitsbench` when it is there.
pub fn exe() -> Option<PathBuf> {
    Some(PathBuf::from(EXE)).filter(|p| crate::spawn::executable(p))
}

pub fn start(euid: u32, socket: &str) {
    let Some(exe) = exe() else { return };
    if let Err(e) = keeper(euid, "bench", exe, vec!["serve".into()], socket) {
        eprintln!("bitscomp: bench: {e} (no night measurements this session)");
    }
}

/// Keeps `exe args` running on a thread of its own (`what` names it in the log) when bitscomp runs as the
/// session's uid 1000 (`euid`): exit 1 says another one holds its place (not restarted), any other end restarts
/// after `next_wait`.
pub fn keeper(euid: u32, what: &str, exe: PathBuf, args: Vec<String>, socket: &str) -> Result<(), String> {
    if euid != 1000 {
        return Err(format!("not starting {} as uid {euid} (only the session's uid 1000)", exe.display()));
    }
    let (what, socket) = (what.to_string(), socket.to_string());
    let spawned = std::thread::Builder::new().name(format!("bitscomp-{what}")).spawn(move || keep(&what, &exe, &args, &socket));
    spawned.map(|_| ()).map_err(|e| format!("no keeper thread: {e}"))
}

/// What a kept service runs: on the desktop's socket, without stdin, ending when its keeper thread does (bitscomp's
/// end, `spawn::ends_with_us`).
pub fn command(exe: &Path, args: &[String], socket: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args).env("WAYLAND_DISPLAY", socket).stdin(std::process::Stdio::null());
    crate::spawn::ends_with_us(&mut cmd);
    cmd
}

fn keep(what: &str, exe: &Path, args: &[String], socket: &str) {
    let mut wait = Duration::ZERO;
    loop {
        let began = Instant::now();
        let code = match command(exe, args, socket).spawn() {
            Ok(mut c) => {
                eprintln!("bitscomp: {what}: started {} {} (pid {})", exe.display(), args.join(" "), c.id());
                match c.wait() {
                    Ok(s) => s.code(),
                    Err(e) => {
                        eprintln!("bitscomp: {what}: waiting for it failed: {e} (not restarted)");
                        return;
                    }
                }
            }
            Err(e) => {
                eprintln!("bitscomp: {what}: {} did not start: {e} (not restarted)", exe.display());
                return;
            }
        };
        if !restart(code) {
            eprintln!("bitscomp: {what}: another one already holds its place (exit 1), not restarted");
            return;
        }
        wait = next_wait(wait, began.elapsed());
        eprintln!("bitscomp: {what}: ended ({}), restart in {} s", code.map_or("signal".to_string(), |c| format!("exit {c}")), wait.as_secs());
        std::thread::sleep(wait);
    }
}

//! RV-8 on the real kernel: a process under the extract worker's seccomp filter (`ctxd::extract::filter`, as
//! `worker_main` installs it) still reads files, but opens no socket, creates, opens for writing or removes no
//! file, and starting a program ends it (SIGSYS). The test binary runs itself as that process.

mod common;
use common::*;
use std::process::Command;

const CHILD: &str = "CTXD_FILTER_CHILD";
const NAME: &str = "a_process_under_the_filter_reads_but_has_no_network_no_programs_and_writes_no_file";

fn outcome<T, E>(r: Result<T, E>) -> &'static str {
    if r.is_ok() { "done" } else { "refused" }
}

/// The filtered side: one line per attempt, then a program start, which must end it.
fn under_the_filter(dir: &str) {
    let dir = std::path::Path::new(dir);
    ctxd::extract::filter::install().unwrap();
    // The harness has written "test ... " on this line already.
    println!();
    println!("read: {}", outcome(std::fs::read(dir.join("brief.txt"))));
    println!("socket: {}", outcome(std::net::TcpListener::bind("127.0.0.1:0")));
    println!("unix socket: {}", outcome(std::os::unix::net::UnixListener::bind(dir.join("s.sock"))));
    println!("create: {}", outcome(std::fs::File::create(dir.join("new.txt"))));
    println!("open for writing: {}", outcome(std::fs::OpenOptions::new().write(true).open(dir.join("brief.txt"))));
    println!("remove: {}", outcome(std::fs::remove_file(dir.join("brief.txt"))));
    println!("rename: {}", outcome(std::fs::rename(dir.join("brief.txt"), dir.join("moved.txt"))));
    println!("start a program:");
    let r = Command::new("/bin/true").status();
    println!("still here after starting a program: {r:?}");
}

/// A process under the extract worker's seccomp filter reads files, and is refused sockets (inet and unix), creating, writing, removing and renaming files, and starting a program.
#[test]
fn a_process_under_the_filter_reads_but_has_no_network_no_programs_and_writes_no_file() {
    if let Some(d) = std::env::var_os(CHILD) {
        return under_the_filter(&d.to_string_lossy());
    }
    let dir = tmp("filter");
    std::fs::write(dir.join("brief.txt"), "Lieber Georg").unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
        .env(CHILD, &dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().filter(|l| l.contains(": ") || l.ends_with(':')).collect();
    assert_eq!(
        lines,
        [
            "read: done",
            "socket: refused",
            "unix socket: refused",
            "create: refused",
            "open for writing: refused",
            "remove: refused",
            "rename: refused",
            "start a program:",
        ],
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(out.status.signal(), Some(31), "ended by SIGSYS: {:?}", out.status);
    assert!(dir.join("brief.txt").is_file() && !dir.join("new.txt").exists() && !dir.join("s.sock").exists());
}

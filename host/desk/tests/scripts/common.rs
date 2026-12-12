//! Shared by the script tests: a temporary folder that every desk path points into, fake programs first on PATH,
//! and throwaway git repositories. No test reaches /var/tmp/claude-v2, /daten, a machine or the network.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub fn desk() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

pub fn script(name: &str) -> String {
    desk().join(name).display().to_string()
}

pub struct Tmp(pub PathBuf);

impl Tmp {
    pub fn new(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("xt-desk-{tag}-{}", std::process::id()));
        if d.exists() {
            std::fs::remove_dir_all(&d).unwrap();
        }
        for sub in ["bin", "base/desk/release", "results", "checkout"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        // ananicy renices every process named bash to -4 a few hundred ms after it starts, which made the nice that
        // a script hands its run depend on timing; a bash by another name keeps the nice it was started with.
        std::os::unix::fs::symlink("/bin/bash", d.join("bin/desk-sh")).unwrap();
        std::fs::write(d.join("gitconfig"), "[user]\n\tname = desk test\n\temail = test@example.invalid\n[init]\n\tdefaultBranch = main\n").unwrap();
        Tmp(d)
    }

    pub fn p(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    pub fn s(&self, rel: &str) -> String {
        self.p(rel).display().to_string()
    }

    /// A program on the test's PATH, ahead of the real one.
    pub fn fake(&self, name: &str, body: &str) {
        let f = self.p("bin").join(name);
        std::fs::write(&f, format!("#!/bin/bash\n{body}\n")).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// bash (as desk-sh) with every desk path inside this folder.
    pub fn bash(&self, args: &[&str]) -> Command {
        let mut c = Command::new(self.p("bin/desk-sh"));
        c.args(args)
            .current_dir(&self.0)
            .env("PATH", format!("{}:{}", self.s("bin"), std::env::var("PATH").unwrap()))
            .env("DESK_BASE", self.p("base"))
            .env("DESK_RESULTS", self.p("results"))
            .env("DESK_CHECKOUT", self.p("checkout"))
            .env("DESK_PREBUILT", self.p("prebuilt"))
            .env("DESK_CONFIG", self.p("desk.env"))
            .env("DESK_FULLRUN_WT", self.p("fullrun"))
            .env("DESK_RELEASE_CHECKOUT", self.p("int-gp"))
            .env("GIT_CONFIG_GLOBAL", self.p("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("DESK_DIR")
            .env_remove("DESK_WAVE")
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_BUILD_JOBS")
            .env_remove("BITSOS_LANE")
            .env_remove("BITSOS_AGENT");
        c
    }

    pub fn git(&self, dir: &str, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(self.p(dir))
            .args(args)
            .env("GIT_CONFIG_GLOBAL", self.p("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} in {dir}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// A repository at `dir` with one commit of `files`.
    pub fn repo(&self, dir: &str, files: &[(&str, &str)]) {
        std::fs::create_dir_all(self.p(dir)).unwrap();
        self.git(dir, &["init", "--quiet"]);
        self.commit(dir, files, "first");
    }

    pub fn commit(&self, dir: &str, files: &[(&str, &str)], msg: &str) -> String {
        for (f, text) in files {
            let p = self.p(dir).join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        self.git(dir, &["add", "-A"]);
        self.git(dir, &["commit", "--quiet", "--allow-empty", "-m", msg]);
        self.git(dir, &["rev-parse", "HEAD"])
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.p(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("note: {} stays: {e}", self.0.display());
        }
    }
}

pub fn run(mut c: Command) -> (i32, String) {
    let out: Output = c.output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

/// The nice value of a process from /proc/<pid>/stat (field 19, counted after the command's closing parenthesis).
pub fn nice_of(stat: &str) -> i32 {
    let rest = &stat[stat.rfind(')').unwrap() + 2..];
    rest.split(' ').nth(16).unwrap().parse().unwrap()
}

pub fn own_nice() -> i32 {
    nice_of(&std::fs::read_to_string("/proc/self/stat").unwrap())
}

/// A held lock, returned once it holds it: one process (bash that becomes sleep) owns the lock's file descriptor,
/// so killing that PID frees the lock (with `flock FILE sleep` the orphaned sleep would keep it).
pub fn hold(file: &Path) -> std::process::Child {
    let child = Command::new("bash").args(["-c", "exec 9<>\"$1\" && flock 9 && exec sleep 300", "hold"]).arg(file).spawn().unwrap();
    for _ in 0..100 {
        let free = Command::new("flock").args(["-n"]).arg(file).arg("true").status().unwrap().success();
        if !free {
            return child;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("flock never took {}", file.display());
}

/// A df that reports `gb` GB free on every disk, so that the runs do not depend on the free space of /tmp.
pub fn fake_df(t: &Tmp, gb: u32) {
    t.fake("df", &format!("echo '    Avail'\necho '  {gb}'"));
}

pub fn release(mut child: std::process::Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The fake cargo of the run tests: it says what it was started with, its nice, its cgroup's CPU weight and whether
/// gate.lock was free, writes the logs and a record a real run writes, and exits with SHIM_EXIT.
pub const CARGO_SHIM: &str = r#"echo "shim: args $*"
echo "shim: pid $$"
echo "shim: nice $(sed 's/.*) //' /proc/$$/stat | cut -d' ' -f17)"
echo "shim: weight $(cat "/sys/fs/cgroup$(cut -d: -f3- /proc/$$/cgroup)/cpu.weight")"
if flock -n "$SHIM_LOCK" true; then echo "shim: gate.lock free"; else echo "shim: gate.lock held"; fi
x=$CARGO_TARGET_DIR/xtask
mkdir -p "$x/runs/zz-10-a" "$x/results"
echo k >"$x/ktest-plain.log"
echo o >"$x/runs/zz-10-a/output.log"
echo '{"id":"host:x"}' >"$x/results/r1.jsonl"
echo "xtask: step host tests: 3 s"
[ -z "${SHIM_SLEEP:-}" ] || sleep "$SHIM_SLEEP"
exit "${SHIM_EXIT:-0}""#;

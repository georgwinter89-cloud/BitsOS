//! The corpus as the normal user (build rule 11, WZ wave 61). V2's `run` starts every program as uid 1000 and this
//! host's xtask runs as its user, so the first pass is uid 1000 on both sides already; what the guard adds is the
//! proof (`abi-whoami` on each side, refused unless both say uid and gid 1000), and what the second pass adds is
//! the user's own surroundings: HOME is the user's own folder, the working directory is that home and
//! XDG_RUNTIME_DIR is set, on V2 `/data/home/1000` (it needs /data), here a fresh folder of this run. A difference that
//! only the normal user meets in his own files shows as `<case>@user`.

use super::{Case, Mcp, Transcript, run_host, run_v2};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The guard program; never a case.
pub const GUARD: &str = "abi-whoami";

pub fn is_guard(program: &str) -> bool {
    program == GUARD
}

/// Where a pass runs: its environment, working directory and the tag of its case names.
pub struct Room {
    pub env: Vec<String>,
    pub cwd: String,
    /// "" for the first pass, "@user" for the second.
    pub tag: &'static str,
}

const RUNTIME_DIR: &str = "/run/user/1000";
/// V2's home of uid 1000 (user/init's passwd line, fs-ext4's data.rs).
pub const V2_HOME: &str = "/data/home/1000";

impl Room {
    /// The first pass: PATH=/bin HOME=/ ABI_TEST=1 in /, the same on both sides.
    pub fn plain() -> Room {
        Room { env: ["PATH=/bin", "HOME=/", "ABI_TEST=1"].map(String::from).to_vec(), cwd: "/".into(), tag: "" }
    }

    /// The second pass in `home`.
    pub fn user(home: &str) -> Room {
        let env = vec!["PATH=/bin".to_string(), format!("HOME={home}"), format!("XDG_RUNTIME_DIR={RUNTIME_DIR}"), "ABI_TEST=1".into()];
        Room { env, cwd: home.to_string(), tag: "@user" }
    }

    /// A case's name in this pass (transcript files, the same/DIFF lines).
    pub fn name(&self, c: &Case) -> String {
        format!("{}{}", c.name, self.tag)
    }

    /// The known-differences key: `<argv>` in both passes, `<argv> @user` in the second only.
    pub fn known_key(&self, k: &str, c: &Case) -> bool {
        let argv = c.argv.join(" ");
        k == argv || (!self.tag.is_empty() && k == format!("{argv} {}", self.tag))
    }
}

/// What `abi-whoami` printed.
#[derive(Debug, PartialEq, Eq)]
pub struct Ids {
    pub uid: u32,
    pub euid: u32,
    pub gid: u32,
    pub egid: u32,
    pub groups: Vec<u32>,
    pub data_state: String,
}

pub fn parse_ids(line: &str) -> Result<Ids, String> {
    let line = line.trim();
    let (ids, data_state) = line.split_once(" data-state=").ok_or_else(|| format!("{GUARD}: no data-state in {line:?}"))?;
    let mut v = [None; 4];
    let mut groups = None;
    for w in ids.split_whitespace() {
        let (k, val) = w.split_once('=').ok_or_else(|| format!("{GUARD}: {w:?} is no key=value"))?;
        let num = |s: &str| s.parse::<u32>().map_err(|_| format!("{GUARD}: {k}={s} is no number"));
        match k {
            "uid" => v[0] = Some(num(val)?),
            "euid" => v[1] = Some(num(val)?),
            "gid" => v[2] = Some(num(val)?),
            "egid" => v[3] = Some(num(val)?),
            "groups" if val == "-" => groups = Some(Vec::new()),
            "groups" => groups = Some(val.split(',').map(num).collect::<Result<Vec<_>, _>>()?),
            _ => return Err(format!("{GUARD}: unknown key {k}")),
        }
    }
    let [Some(uid), Some(euid), Some(gid), Some(egid)] = v else { return Err(format!("{GUARD}: an id is missing in {line:?}")) };
    let groups = groups.ok_or_else(|| format!("{GUARD}: no groups in {line:?}"))?;
    Ok(Ids { uid, euid, gid, egid, groups, data_state: data_state.to_string() })
}

/// Both sides must be the normal user: uid, euid, gid and egid 1000.
pub fn guard(side: &str, t: &Transcript) -> Result<Ids, String> {
    if t.end != "exit 0" {
        return Err(format!("{side}: {GUARD} ended with {} ({})", t.end, t.stderr.trim()));
    }
    let ids = parse_ids(&t.stdout)?;
    if [ids.uid, ids.euid, ids.gid, ids.egid] != [1000; 4] {
        return Err(format!("{side}: the corpus would run as uid {} euid {} gid {} egid {}, not as the normal user 1000 (build rule 11)", ids.uid, ids.euid, ids.gid, ids.egid));
    }
    Ok(ids)
}

fn guard_case() -> Case {
    Case { name: GUARD.into(), program: GUARD.into(), argv: vec![GUARD.into()], stdin: Vec::new() }
}

fn groups(ids: &Ids) -> String {
    if ids.groups.is_empty() { "none".into() } else { ids.groups.iter().map(u32::to_string).collect::<Vec<_>>().join(",") }
}

/// The host's guard, and the fresh home of its user pass.
pub fn host(exe: &Path, outdir: &Path) -> Result<PathBuf, String> {
    let ids = guard("CachyOS", &run_host(exe, &guard_case(), &Room::plain())?)?;
    println!("abi-diff: CachyOS runs the corpus as uid {} gid {}, groups {}", ids.uid, ids.gid, groups(&ids));
    let home = outdir.join("home");
    crate::util::clear_dir(&home)?;
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("{}: {e}", home.display()))?;
    Ok(home)
}

/// The wait for /data on V2: `see` reads one state of `/run/bitsos/data-state` and answers true once /data is
/// mounted writable. The kernel's phases only go forward (`waiting`, `creating`, then an end; crates/fs-ext4's
/// data.rs), so only a step forward is progress: the wait ends on a state that stays for `STILL` without one, and
/// refuses a state that goes back (it would reset the clock for ever) or one that is neither coming nor writable.
#[derive(Default)]
pub struct DataWait {
    last: Option<(usize, Instant)>,
}

/// The coming states in their order.
const COMING: [&str; 2] = ["waiting", "creating"];

impl DataWait {
    pub const STILL: Duration = Duration::from_secs(300);

    pub fn see(&mut self, s: &str, now: Instant) -> Result<bool, String> {
        if s.starts_with("mounted ") && s.split_whitespace().nth(2) == Some("rw") {
            return Ok(true);
        }
        let Some(rank) = COMING.iter().position(|c| *c == s) else {
            return Err(format!("V2: the pass as the user needs a writable /data for {V2_HOME}; /run/bitsos/data-state says {s:?}"));
        };
        match self.last {
            Some((was, _)) if rank < was => Err(format!("V2: /run/bitsos/data-state went back from {:?} to {s:?}", COMING[was])),
            Some((was, since)) if rank == was => {
                if now.duration_since(since) > Self::STILL {
                    return Err(format!("V2: /data stayed {s:?} for {} s", Self::STILL.as_secs()));
                }
                Ok(false)
            }
            _ => {
                self.last = Some((rank, now));
                Ok(false)
            }
        }
    }
}

/// V2's guard; then the wait for a writable /data (`DataWait`).
pub fn v2(m: &mut Mcp) -> Result<(), String> {
    let mut wait = DataWait::default();
    let mut first = true;
    loop {
        let ids = guard("V2", &run_v2(m, &guard_case(), &Room::plain())?)?;
        if first {
            println!("abi-diff: V2 runs the corpus as uid {} gid {}, groups {}", ids.uid, ids.gid, groups(&ids));
            first = false;
        }
        if wait.see(&ids.data_state, Instant::now())? {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
#[path = "uid_tests.rs"]
mod tests;

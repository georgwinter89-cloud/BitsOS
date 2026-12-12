//! The kernel's lines (`/dev/bitsos/access`, vfs::access::drain) turned into entries: program paths from the
//! program lines, kernel times (ns since boot) into wall time by the batch's last line (`now`).

use crate::model::Entry;
use mcpreg::Json;
use std::collections::BTreeMap;

#[derive(Debug, Default, PartialEq)]
pub struct Batch {
    pub entries: Vec<Entry>,
    /// The batch ended with the kernel's status line.
    pub complete: bool,
    pub on: bool,
    /// Records the kernel lost in full rings since boot, and cut by this read.
    pub lost: u64,
    pub cut: u64,
    /// Lines that were not JSON (left out), and entries of a program the batch never announced (kept as uid 0
    /// without a path).
    pub bad_lines: u64,
    pub unknown_programs: u64,
}

/// Whether the last batch had lines left out or unknown programs: the service says each once per change.
#[derive(Debug, Default, PartialEq)]
pub struct Flaws {
    bad: bool,
    unknown: bool,
}

impl Flaws {
    /// The lines to say for `b` (only what newly went wrong); costs two compares when nothing did.
    pub fn update(&mut self, b: &Batch) -> Vec<String> {
        let now = Flaws { bad: b.bad_lines > 0, unknown: b.unknown_programs > 0 };
        let mut say = Vec::new();
        if now.bad && !self.bad {
            say.push(format!("kernel.bad_lines: {} lines of the batch were not JSON and are left out", b.bad_lines));
        }
        if now.unknown && !self.unknown {
            // decision for Georg, cleanup-survey.md: such entries show as root's without a program path.
            say.push(format!("kernel.unknown_program: {} entries name a program the batch did not announce: kept as uid 0 without a path", b.unknown_programs));
        }
        *self = now;
        say
    }
}

/// Whether `text` holds a whole batch (its status line came).
pub fn complete(text: &str) -> bool {
    text.lines().any(|l| l.starts_with("{\"s\":"))
}

/// One batch. `wall_now_ms`: the wall clock when it was read (the status line's `now` is the same moment).
pub fn parse(text: &str, wall_now_ms: u64) -> Batch {
    let mut b = Batch::default();
    let mut progs: BTreeMap<(u64, u64), (u32, String)> = BTreeMap::new();
    let mut raw: Vec<Json> = Vec::new();
    let mut now_ns = 0u64;
    for line in text.lines() {
        let Ok(j) = Json::parse(line) else {
            b.bad_lines += u64::from(!line.trim().is_empty());
            continue;
        };
        let u = |k: &str| j.get(k).and_then(Json::as_u64);
        if let Some(p) = u("p") {
            let exe = j.get("exe").and_then(Json::as_str).unwrap_or("").to_string();
            progs.insert((p, u("start").unwrap_or(0)), (u("uid").unwrap_or(0) as u32, exe));
        } else if u("s").is_some() {
            b.complete = true;
            b.on = j.get("on").and_then(Json::as_bool).unwrap_or(false);
            b.lost = u("lost").unwrap_or(0);
            b.cut = u("cut").unwrap_or(0);
            now_ns = u("now").unwrap_or(0);
        } else if u("pid").is_some() {
            raw.push(j);
        }
    }
    if now_ns == 0 {
        now_ns = raw.iter().filter_map(|j| j.get("t1").and_then(Json::as_u64)).max().unwrap_or(0);
    }
    let wall = |t: u64| wall_now_ms.saturating_sub(now_ns.saturating_sub(t) / 1_000_000);
    for j in raw {
        let s = |k: &str| j.get(k).and_then(Json::as_str).unwrap_or("").to_string();
        let u = |k: &str| j.get(k).and_then(Json::as_u64).unwrap_or(0);
        let (pid, start) = (u("pid"), u("start"));
        let kind = s("k");
        let what = match kind.as_str() {
            "read" | "write" | "create" | "unlink" | "rename" => s("dir"),
            "device" | "exec" | "setid" => s("path"),
            "connect" | "listen" | "accept" | "netclose" => s("addr"),
            "caps" => u("caps").to_string(),
            "ptrace" => u("target").to_string(),
            _ => continue,
        };
        let (uid, exe) = match progs.get(&(pid, start)) {
            Some(p) => p.clone(),
            None => {
                b.unknown_programs += 1;
                (0, String::new())
            }
        };
        b.entries.push(Entry {
            t0: wall(u("t0")),
            t1: wall(u("t1")),
            exe,
            pid: pid as u32,
            uid,
            kind,
            what,
            name: s("name"),
            proto: s("proto"),
            port: u("port") as u16,
            write: j.get("w").and_then(Json::as_bool).unwrap_or(false),
            n: u("n").max(1),
            tx: u("tx"),
            rx: u("rx"),
            new: false,
        });
    }
    b
}

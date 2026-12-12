//! Reading one process from /proc/<pid>/{stat,status,cmdline,comm}; every value optional.

use std::collections::BTreeMap;
use svcevents::q;

/// An error procs goes on after (B6): one svcevents line, the first time per event name (top repeats its reads
/// every frame, and the same failure is the same state).
pub fn warn_once(name: &str, fields: &str) {
    svcevents::shared("procs").emit_once(svcevents::Level::Warn, name, fields);
}

/// A process that ended between the readdir and the read: its files are gone (ENOENT) or answer ESRCH.
fn gone(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(3)
}

/// A /proc file of a process, `None` when the process is gone; another error is reported and read as missing.
fn proc_file<T>(path: &str, read: fn(&str) -> std::io::Result<T>) -> Option<T> {
    match read(path) {
        Ok(v) => Some(v),
        Err(e) => {
            if !gone(&e) {
                warn_once("proc_file.failed", &svcevents::io_fields(std::path::Path::new(path), &e));
            }
            None
        }
    }
}

pub struct Proc {
    pub pid: u32,
    pub comm: String,
    pub state: char,
    pub ppid: Option<u32>,
    pub uid: Option<u32>,
    pub threads: Option<u32>,
    pub rss_kb: Option<u64>,
    pub vsz_kb: Option<u64>,
    /// utime + stime in USER_HZ ticks.
    pub ticks: Option<u64>,
    pub argv: Vec<String>,
}

impl Proc {
    /// The command line, or `[comm]` when it is empty (kernel threads, zombies), as ps shows them.
    pub fn cmd(&self) -> String {
        if self.argv.is_empty() { format!("[{}]", self.comm) } else { self.argv.join(" ") }
    }
}

/// The numeric entries of /proc, sorted.
pub fn list_pids() -> std::io::Result<Vec<u32>> {
    let mut v = Vec::new();
    for e in std::fs::read_dir("/proc")? {
        match e {
            Ok(e) => v.extend(e.file_name().to_str().and_then(|n| n.parse::<u32>().ok())),
            Err(e) => warn_once("readdir.failed", &format!("err={}", q(&e.to_string()))),
        }
    }
    v.sort_unstable();
    Ok(v)
}

/// `pid (comm) S f4 f5 ...`: comm and the fields after it (index 0 = field 3, the state).
pub fn parse_stat(s: &str) -> Option<(String, Vec<&str>)> {
    let open = s.find('(')?;
    let close = s.rfind(')')?;
    if close < open {
        return None;
    }
    Some((s[open + 1..close].to_string(), s[close + 1..].split_whitespace().collect()))
}

/// `Key:\tvalue` lines of /proc/<pid>/status or /proc/meminfo; the first number of each value.
pub fn key_numbers(s: &str) -> BTreeMap<String, u64> {
    s.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((k.trim().to_string(), v.split_whitespace().next()?.parse().ok()?))
        })
        .collect()
}

/// /proc/meminfo's numbers; an unreadable file is reported and shows as no numbers ("-").
pub fn meminfo() -> BTreeMap<String, u64> {
    match std::fs::read_to_string("/proc/meminfo") {
        Ok(s) => key_numbers(&s),
        Err(e) => {
            warn_once("meminfo.failed", &format!("err={}", q(&e.to_string())));
            BTreeMap::new()
        }
    }
}

/// NUL-separated arguments; an empty argument stays (`sh -c ''`), only the piece after the final NUL goes.
pub fn split_cmdline(b: &[u8]) -> Vec<String> {
    if b.is_empty() {
        return Vec::new();
    }
    let b = b.strip_suffix(&[0]).unwrap_or(b);
    b.split(|&c| c == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect()
}

/// None when the process is gone (or its stat unreadable, reported): the caller skips it. A status or cmdline
/// that went away meanwhile reads as empty.
pub fn read_proc(pid: u32) -> Option<Proc> {
    let stat = proc_file(&format!("/proc/{pid}/stat"), |p| std::fs::read_to_string(p))?;
    let (comm, f) = parse_stat(&stat)?;
    // Field n of do_task_stat is f[n - 3].
    let field = |n: usize| f.get(n - 3).and_then(|v| v.parse::<u64>().ok());
    let status = proc_file(&format!("/proc/{pid}/status"), |p| std::fs::read_to_string(p)).map(|s| key_numbers(&s)).unwrap_or_default();
    let argv = proc_file(&format!("/proc/{pid}/cmdline"), |p| std::fs::read(p)).map(|b| split_cmdline(&b)).unwrap_or_default();
    Some(Proc {
        pid,
        comm,
        state: f.first().and_then(|s| s.chars().next()).unwrap_or('?'),
        ppid: field(4).map(|v| v as u32),
        uid: status.get("Uid").map(|v| *v as u32),
        threads: field(20).or_else(|| status.get("Threads").copied()).map(|v| v as u32),
        rss_kb: field(24).map(|p| p * 4).or_else(|| status.get("VmRSS").copied()),
        vsz_kb: field(23).map(|b| b / 1024).or_else(|| status.get("VmSize").copied()),
        ticks: field(14).zip(field(15)).map(|(u, s)| u + s),
        argv,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proc_file_that_fails_reads_as_missing_and_only_a_gone_process_is_quiet() {
        assert!(gone(&std::io::Error::from(std::io::ErrorKind::NotFound)));
        assert!(gone(&std::io::Error::from_raw_os_error(3)));
        assert!(!gone(&std::io::Error::from_raw_os_error(5)));
        assert!(!gone(&std::io::Error::from_raw_os_error(21)));
        assert!(proc_file("/proc/no-such-process/stat", |p| std::fs::read_to_string(p)).is_none());
        // A read that fails otherwise (EISDIR here) is reported and still reads as missing, as before.
        let dir = std::env::temp_dir();
        assert!(proc_file(&dir.to_string_lossy(), |p| std::fs::read_to_string(p)).is_none());
        assert_eq!(proc_file("/proc/self/stat", |p| std::fs::read_to_string(p)).map(|s| s.is_empty()), Some(false));
    }

    #[test]
    fn stat_with_odd_comm() {
        let (c, f) = parse_stat("42 (a) b (c)) S 1 42 42 0 -1").unwrap();
        assert_eq!(c, "a) b (c)");
        assert_eq!(f[0], "S");
        assert_eq!(f[1], "1");
        assert!(parse_stat("garbage").is_none());
    }

    #[test]
    fn cmdline_keeps_empty_arguments() {
        assert_eq!(split_cmdline(b"sh\0-c\0\0"), ["sh", "-c", ""]);
        assert_eq!(split_cmdline(b"a\0b\0"), ["a", "b"]);
        assert_eq!(split_cmdline(b"no-nul"), ["no-nul"]);
        assert!(split_cmdline(b"").is_empty());
    }

    #[test]
    fn status_numbers() {
        let m = key_numbers("Name:\tx\nUid:\t1000\t1000\t1000\t1000\nVmRSS:\t   123 kB\n");
        assert_eq!(m.get("Uid"), Some(&1000));
        assert_eq!(m.get("VmRSS"), Some(&123));
        assert!(!m.contains_key("Name"));
    }
}

//! What a scenario script says about itself: its marks, the `#` lines of its leading comment block (the lines before
//! the first one that is neither empty nor a comment). The one reader of them (the runs and the register).
//!
//! `# slow`, `# helper`, `# minipc: <where its checks run now>`, `# time-limit: <seconds>`, and for the register
//! `# proves: <one line>`, `# run: <fixed run>` (only where it contradicts nothing the register derives), `# vcpus: <n>`
//! (the most vCPUs its guests have at one time), `# mem: <n>G|<n>M|0` (their most memory at one time), `# judges-time`
//! (it judges a wall-clock bound).
use crate::util::*;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    /// `# slow`: fullrun --quick leaves it out.
    pub slow: bool,
    /// Georg 30.10., programs only on the Mini-PC: a script that boots a program tree in QEMU says `# minipc: <where
    /// its checks run now>`; no regular QEMU run starts it.
    pub minipc: bool,
    /// `# helper`: the scenarios call it with arguments; no run starts it by itself.
    pub helper: bool,
    /// `# time-limit: <seconds>` (see `suite::script_limit`).
    pub limit: Option<u64>,
    pub proves: Option<String>,
    pub run: Option<String>,
    pub vcpus: Option<u32>,
    pub mem: Option<String>,
    pub judges_time: bool,
    /// Marks whose value does not read (a number that is none, an empty proves line): the register shows them.
    pub bad: Vec<String>,
}

/// The leading comment block of a script.
pub fn head(text: &str) -> Vec<&str> {
    text.lines().take_while(|l| l.trim().is_empty() || l.starts_with('#')).filter(|l| l.starts_with('#')).collect()
}

/// `G` or `M` after a whole number, or `0` (no guest): what the scheduler reads (crate::sched::mark_mb).
fn mem_ok(v: &str) -> bool {
    crate::sched::mark_mb(v).is_some()
}

pub fn parse(text: &str) -> Marks {
    let mut m = Marks::default();
    for l in head(text) {
        let t = l.trim_start_matches('#').trim();
        let value = |key: &str| t.strip_prefix(key).map(str::trim);
        // A flag is its whole word, or the word and a colon: in a long header, prose such as "helper script for" or
        // "slowly" would leave a scenario out of every run.
        let flag = |w: &str| t.strip_prefix(w).is_some_and(|r| r.is_empty() || r.starts_with(':'));
        if flag("slow") {
            m.slow = true;
        }
        if t.starts_with("minipc:") {
            m.minipc = true;
        }
        if flag("helper") {
            m.helper = true;
        }
        if t == "judges-time" {
            m.judges_time = true;
        }
        if let Some(v) = value("time-limit:") {
            match v.parse::<u64>() {
                Ok(n) => m.limit = m.limit.or(Some(n)),
                Err(_) => m.bad.push(format!("time-limit {v:?} is no number of seconds, the default counts")),
            }
        }
        if let Some(v) = value("proves:") {
            if v.is_empty() { m.bad.push("an empty proves line".into()) } else { m.proves = m.proves.take().or(Some(v.to_string())) }
        }
        if let Some(v) = value("run:") {
            m.run = m.run.take().or(Some(v.to_string()));
        }
        if let Some(v) = value("vcpus:") {
            match v.parse::<u32>() {
                Ok(n) => m.vcpus = m.vcpus.or(Some(n)),
                Err(_) => m.bad.push(format!("vcpus {v:?} is no number")),
            }
        }
        if let Some(v) = value("mem:") {
            if mem_ok(v) { m.mem = m.mem.take().or(Some(v.to_string())) } else { m.bad.push(format!("mem {v:?} is not <n>G or <n>M")) }
        }
    }
    m
}

/// A script that cannot be read has no marks, as always: a run starts it, and bash then fails on it (red). The read
/// error is reported, and so is a mark whose value does not read.
pub fn marks(path: &Path) -> Marks {
    let Some(s) = report(std::fs::read_to_string(path), || format!("cannot read the marks of {}", path.display())) else { return Marks::default() };
    let m = parse(&s);
    for b in &m.bad {
        warn(&format!("{}", path.display()), b);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every mark is read from the whole leading comment block.
    #[test]
    fn the_leading_block_holds_every_mark() {
        let m = parse(
            "#!/usr/bin/env bash\n# SN-3: a long header\n# that goes on\n#\n# over more lines\n\n# slow\n# proves: the mixer keeps both streams\n\
             # run: fullrun\n# vcpus: 4\n# mem: 4G\n# judges-time\n# time-limit: 1800\nset -e\n# slow helper minipc: after the block\n",
        );
        assert!(m.slow && !m.helper && !m.minipc && m.judges_time);
        assert_eq!((m.limit, m.vcpus, m.mem.as_deref(), m.run.as_deref()), (Some(1800), Some(4), Some("4G"), Some("fullrun")));
        assert_eq!(m.proves.as_deref(), Some("the mixer keeps both streams"));
        assert!(m.bad.is_empty());
    }

    /// Prose in a header is no mark, and a mark whose value does not read is reported.
    /// A flag is its whole word, or the word and a colon.
    #[test]
    fn prose_and_bad_values_are_no_marks() {
        let m = parse("#!/bin/bash\n# run): refuse instead\n# runs host/tests/x\n# proves that it works\n# vcpus: many\n# mem: 4\n# time-limit: soon\n# proves:\n");
        assert_eq!(m.run, None);
        assert_eq!(m.proves, None);
        assert_eq!((m.vcpus, m.mem.as_deref(), m.limit), (None, None, None));
        assert_eq!(m.bad.len(), 4, "{:?}", m.bad);
        let none = parse("#!/bin/bash\n# vcpus: 0\n# mem: 0\n");
        assert_eq!((none.vcpus, none.mem.as_deref(), none.bad.len()), (Some(0), Some("0"), 0), "a script with no guest");
        assert!(!parse("echo x\n# slow\n").slow, "a mark after the first command is none");
        let prose = parse("#!/bin/bash\n# helper script for the launchers\n# slowly fills the disk\n# slow-ish\n");
        assert!(!prose.helper && !prose.slow, "{prose:?}");
        let colon = parse("#!/bin/bash\n# helper: 40-crash.sh\n# slow: 20 minutes\n");
        assert!(colon.helper && colon.slow);
    }

    /// The window grew from the first five lines to the leading block: the marks the runs read stay the same on every
    /// script of the tree (the counts of 26.11.: 107 slow, 11 time limits, 3 helpers, 1 minipc).
    #[test]
    fn the_wider_window_changes_no_mark_of_the_tree() {
        let root = crate::util::root();
        let mut n = 0;
        for d in crate::util::list_dir(&root.join("host/tests")).unwrap().into_iter().filter(|e| e.path().is_dir()) {
            for f in crate::util::list_dir(&d.path()).unwrap().into_iter().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "sh")) {
                let text = std::fs::read_to_string(&f).unwrap();
                // The reader of the first five lines as it was.
                let five: Vec<&str> = text.lines().take(5).collect();
                let marked = |w: &str| five.iter().any(|l| l.starts_with('#') && l.trim_start_matches('#').trim().starts_with(w));
                let limit = five.iter().find_map(|l| l.strip_prefix('#')?.trim().strip_prefix("time-limit:")?.trim().parse::<u64>().ok());
                let new = parse(&text);
                let f = f.display();
                assert_eq!((marked("slow"), marked("minipc:"), marked("helper"), limit), (new.slow, new.minipc, new.helper, new.limit), "{f}");
                n += 1;
            }
        }
        assert!(n > 200, "{n} scripts");
    }
}

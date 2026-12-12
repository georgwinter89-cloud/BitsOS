//! The seconds the scheduler orders its jobs by, from the result records of earlier gate runs (testreg::record): a
//! scenario's from its test line, a ktest boot's from the image and guest phase lines the boot wrote under its name;
//! the median over the runs. Runs of one test alone are left out: their seconds were measured on a quiet host.
use crate::testreg::views::{PhaseRec, Rec, quantile, read_gate};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Default, PartialEq)]
pub struct Durations {
    /// `<folder>/<script>` -> median seconds.
    pub scenario: BTreeMap<String, f64>,
    /// A ktest boot's name (its QEMU name) -> median seconds of its image and its guest.
    pub boot: BTreeMap<String, f64>,
}

fn median(by: BTreeMap<(String, String), f64>) -> BTreeMap<String, f64> {
    let mut per: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for ((_, name), s) in by {
        per.entry(name).or_default().push(s);
    }
    per.into_iter()
        .map(|(n, mut v)| {
            v.sort_by(f64::total_cmp);
            (n, quantile(&v, 0.5))
        })
        .collect()
}

/// The durations in the records of gate runs (testreg::views::gate_recs).
pub fn from_recs(tests: &[Rec], phases: &[PhaseRec]) -> Durations {
    let mut scen: BTreeMap<(String, String), f64> = BTreeMap::new();
    let mut boot: BTreeMap<(String, String), f64> = BTreeMap::new();
    for t in tests {
        if let (Some(name), Some(secs)) = (t.id.strip_prefix("scenario:"), t.secs) {
            scen.insert((t.run.clone(), name.to_string()), secs);
        }
    }
    // A scenario's children write phases too; a gate's own boots write them (image and guest) with no scenario.
    for p in phases.iter().filter(|p| p.scenario.is_none()) {
        *boot.entry((p.run.clone(), p.name.clone())).or_insert(0.0) += p.secs;
    }
    Durations { scenario: median(scen), boot: median(boot) }
}

/// The durations of the gate runs' files below `dir` (this tree's `target/xtask/results`), read as
/// testreg::views::read_gate reads them: a run file that cannot be read is said with its name and left out.
pub fn read(dir: &Path) -> Result<Durations, String> {
    let (tests, phases) = read_gate(&[dir.to_path_buf()])?;
    Ok(from_recs(&tests, &phases))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi_diff::Json;

    /// The durations of run-file lines, as `read` takes them from a file.
    fn from_lines(text: &str) -> Durations {
        let lines: Vec<Json> = text.lines().map(|l| Json::parse(l).unwrap()).collect();
        let (tests, phases) = crate::testreg::views::gate_recs(&lines);
        from_recs(&tests, &phases)
    }

    /// The median over gate runs: a scenario's test seconds, a boot's image plus guest; alone runs and a scenario's
    /// children's phases are left out.
    #[test]
    fn medians_of_gate_runs_only() {
        let d = from_lines(concat!(
            r#"{"type":"test","run":"g1","kind":"gate","id":"scenario:nv/10-nvme","result":"pass","secs":100}"#,
            "\n",
            r#"{"type":"test","run":"g2","kind":"gate","id":"scenario:nv/10-nvme","result":"fail","secs":300}"#,
            "\n",
            r#"{"type":"test","run":"g3","kind":"fullrun","id":"scenario:nv/10-nvme","result":"pass","secs":200}"#,
            "\n",
            r#"{"type":"test","run":"a1","kind":"scenario","id":"scenario:nv/10-nvme","result":"pass","secs":1}"#,
            "\n",
            r#"{"type":"test","run":"g1","kind":"gate","id":"ktest:mm.a","result":"pass","secs":5}"#,
            "\n",
            r#"{"type":"phase","run":"g1","kind":"gate","phase":"image","name":"ktest-gx","secs":60}"#,
            "\n",
            r#"{"type":"phase","run":"g1","kind":"gate","phase":"guest","name":"ktest-gx","secs":240}"#,
            "\n",
            r#"{"type":"phase","run":"g1","kind":"gate","scenario":"nv/10-nvme","phase":"guest","name":"nv","secs":9}"#,
            "\n",
            r#"{"type":"phase","run":"k1","kind":"ktest","phase":"guest","name":"ktest-gx","secs":10}"#,
        ));
        assert_eq!(d.scenario.into_iter().collect::<Vec<_>>(), [("nv/10-nvme".to_string(), 200.0)]);
        assert_eq!(d.boot.into_iter().collect::<Vec<_>>(), [("ktest-gx".to_string(), 300.0)]);
    }

    /// A run file that cannot be read (here one that is no text) is left out, and said; the other runs still count.
    #[test]
    fn an_unreadable_run_file_leaves_the_others() {
        let dir = std::env::temp_dir().join(format!("xt-sched-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("broken.jsonl"), [0xff, 0xfe, b'\n']).unwrap();
        crate::util::take_warnings();
        std::fs::write(dir.join("g1.jsonl"), "{\"type\":\"test\",\"run\":\"g1\",\"kind\":\"gate\",\"id\":\"scenario:nv/10-nvme\",\"result\":\"pass\",\"secs\":7}\n").unwrap();
        let d = read(&dir).unwrap();
        assert!(crate::util::take_warnings().iter().any(|w| w.contains("broken.jsonl")));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(d.scenario.into_iter().collect::<Vec<_>>(), [("nv/10-nvme".to_string(), 7.0)]);
    }

    /// A results folder that is not there is an error with its name (the gate opens it before it reads).
    #[test]
    fn a_missing_folder_is_an_error() {
        let e = read(Path::new("/nonexistent/results")).unwrap_err();
        assert!(e.contains("/nonexistent/results"), "{e}");
    }
}

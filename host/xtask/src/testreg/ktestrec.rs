//! A ktest boot's results as records: one line per test that ran in it. A test of another run is not one; a test
//! the boot holds red after its own `ok` (a `KTEST note`) or one that skipped itself is a failure, as the boot's
//! verdict counts it (`ktest::Summary::problems`).
use super::id::TestId;
use super::record::{Outcome, Run, TestRec};
use crate::ktest::Summary;
use crate::qemu::QemuOpts;
use std::collections::BTreeMap;

/// One test's outcome in a boot: seconds, and what made it red (each FAIL, note and skip line's text, in that order).
pub type BootOutcome = (Outcome, Option<f64>, Option<String>);

/// Each test of the boot with its outcome, in name order.
pub fn outcomes(s: &Summary) -> BTreeMap<&str, BootOutcome> {
    let mut m: BTreeMap<&str, BootOutcome> = BTreeMap::new();
    for (n, ms) in &s.ok {
        m.insert(n.as_str(), (Outcome::Pass, ms.map(|ms| ms as f64 / 1000.0), None));
    }
    let fails = s.fails.iter().map(|(n, w)| (n, w.clone()));
    let notes = s.notes.iter().map(|(n, w)| (n, format!("note: {w}")));
    let skips = s.skips.iter().filter(|(_, why)| !crate::ledger::is_other_run(why)).map(|(n, w)| (n, format!("skip: {w}")));
    for (n, why) in fails.chain(notes).chain(skips) {
        let e = m.entry(n.as_str()).or_insert((Outcome::Fail, None, None));
        e.0 = Outcome::Fail;
        e.2 = Some(match e.2.take() {
            Some(m) => format!("{m}; {why}"),
            None => why,
        });
    }
    m
}

/// The records of one boot: `step` is the gate step (or the alone command, or the scenario), `boot` the boot.
pub fn write(run: &Run, s: &Summary, step: &str, boot: &str, q: &QemuOpts) {
    for (n, (outcome, secs, message)) in outcomes(s) {
        if !crate::stable::is_ktest_name(n) {
            crate::util::warn("results", &format!("boot {boot}: {n:?} is no ktest name, not recorded"));
            continue;
        }
        let mut r = TestRec::new(TestId::Ktest(n.to_string()), outcome);
        (r.secs, r.message) = (secs, message);
        r.step = Some(step.to_string());
        r.boot = Some(boot.to_string());
        r.vcpus = Some(crate::qemu::vcpus(q));
        r.mem = Some(q.mem.clone());
        run.test(&r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A boot gives one outcome per test that ran in it, red as the boot counts it, with the text of every line that
    /// made it red.
    #[test]
    fn a_boot_gives_one_outcome_per_test_that_ran() {
        let s = crate::ktest::parse(
            "KTEST start count=5 filter=\nKTEST ok a.one (1500 ms)\nKTEST ok b.noted (2 ms)\nKTEST note b.noted: nmi sample: Timeout\n\
             KTEST FAIL c.red: 3 != 4\nKTEST note c.red: late\nKTEST skip d.other: class Program belongs to another run\nKTEST skip e.self: no card\n\
             KTEST ok f.script (checked by this script)\nKTEST done passed=3 failed=1 skipped=2\n",
        );
        let o = outcomes(&s);
        let some = |m: &str| Some(m.to_string());
        assert_eq!(o.get("a.one"), Some(&(Outcome::Pass, Some(1.5), None)));
        assert_eq!(o.get("b.noted"), Some(&(Outcome::Fail, Some(0.002), some("note: nmi sample: Timeout"))));
        assert_eq!(o.get("c.red"), Some(&(Outcome::Fail, None, some("3 != 4; note: late"))));
        assert_eq!(o.get("e.self"), Some(&(Outcome::Fail, None, some("skip: no card"))));
        assert_eq!(o.get("f.script"), Some(&(Outcome::Pass, None, None)));
        assert!(!o.contains_key("d.other"));
        assert_eq!(o.len(), 5);
    }
}

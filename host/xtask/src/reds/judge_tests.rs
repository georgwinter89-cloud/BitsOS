//! Host tests of one gate judged, with fake records and scripted reruns.
use super::*;
use crate::reds::derive::tests::rec;
use crate::reds::rerun::How;
use crate::reds::table::parse;
use crate::testreg::record::RunKind;
use crate::testreg::views::Rec;
use std::collections::BTreeMap;

const GATE: &str = "2026-11-26-200000-gate-1";

fn table() -> Table {
    let h = crate::reds::table::HEADER;
    parse(&format!(
        "{h}\n|---|---|---|---|---|---|---|---|---|---|---|---|\n\
         | `ktest:dp.fbdev.shot` | the holder drew only * frames | load | DP | 2026-11-24 | 2026-11-24 | 2 | 2 | 0 | 0 | W60 | open |\n\
         | `ktest:sched.preempt.hook` | * | load | SC | - | - | 0 | 0 | 0 | 0 | - | watch |\n\
         | `ktest:mm.compact.restore` | tries ended | race | MM | 2026-11-01 | 2026-11-01 | 1 | 5 | 3 | 3 | W58 | closed |\n\nCounted through: none\n"
    ))
    .unwrap()
}

/// Trials scripted per ktest name; each trial's records land in `alone`, one run of kind `reds`.
struct Fake<'a> {
    script: BTreeMap<&'static str, &'static str>,
    alone: &'a std::cell::RefCell<Vec<Rec>>,
}

const REDS: &str = "2026-11-26-230000-reds-1";

impl Runner for Fake<'_> {
    fn run(&mut self, how: &How) -> Result<Vec<Rec>, String> {
        let How::Ktest { name, .. } = how else { return Err("only ktests here".into()) };
        let out = self.script.get(name.as_str()).copied().unwrap_or("fail");
        if out == "error" {
            return Err(format!("xtask ktest {name} startet nicht: No such file or directory (os error 2)"));
        }
        if out == "none" {
            return Ok(vec![]);
        }
        let mut r = rec(&format!("ktest:{name}"), out, Some("ktest"), (out == "fail").then_some("red alone"));
        (r.run, r.kind) = (REDS.into(), RunKind::Reds);
        self.alone.borrow_mut().push(r.clone());
        Ok(vec![r])
    }

    fn written(&self) -> Result<Vec<RunRecs>, String> {
        Ok(vec![RunRecs { id: REDS.into(), kind: RunKind::Reds, recs: self.alone.borrow().clone() }])
    }
}

fn gate_recs() -> Vec<Rec> {
    vec![
        rec("ktest:dp.fbdev.shot", "fail", Some("ktest release"), Some("the holder drew only 13 frames during 24 shots")),
        rec("ktest:dp.fbdev.shot_other", "pass", Some("ktest release"), None),
        rec("ktest:sched.preempt.hook", "fail", Some("ktest"), Some("a pending reschedule did not preempt (smp_ktests.rs:578)")),
        rec("ktest:mm.new.load", "fail", Some("ktest"), Some("waited 12 ms")),
        rec("ktest:mm.new.real", "fail", Some("ktest"), Some("3 != 4")),
        rec("ktest:mm.compact.restore", "fail", Some("ktest"), Some("tries ended without a page")),
        rec("step:ktest", "fail", Some("ktest"), Some("ktest: red")),
        rec("step:ktest release", "fail", Some("ktest release"), Some("ktest: red")),
        rec("step:drop-bounds", "fail", Some("drop-bounds"), Some("drop-bounds gate: OFFENDER x.rs:45")),
    ]
}

fn judge_once(t: &mut Table, script: &[(&'static str, &'static str)]) -> Judged {
    let gate = RunRecs { id: GATE.into(), kind: RunKind::Gate, recs: gate_recs() };
    let alone = std::cell::RefCell::new(Vec::new());
    let mut fake = Fake { script: script.iter().copied().collect(), alone: &alone };
    judge(t, &gate, &[], &mut fake, 59, &crate::reds::owner_of).unwrap()
}

fn line<'a>(j: &'a Judged, id: &str) -> &'a Line {
    j.lines.iter().find(|l| l.red.id.to_string() == id).unwrap_or_else(|| panic!("{id}"))
}

/// Every red is listed with its row and cause; a known row and a load verdict label a red but the command stays red
/// while one own red is real.
#[test]
fn every_red_is_listed_and_a_row_only_labels_it() {
    let mut t = table();
    let script = [("dp.fbdev.shot", "pass"), ("sched.preempt.hook", "pass"), ("mm.new.load", "pass"), ("mm.new.real", "fail"), ("mm.compact.restore", "fail")];
    let j = judge_once(&mut t, &script);
    assert_eq!(j.lines.len(), 8, "every red of the run, the collectors included");
    let dp = line(&j, "ktest:dp.fbdev.shot");
    assert!(dp.is_load() && dp.cause.contains("nur unter Last") && dp.next.contains("bekannt"), "{dp:?}");
    let row = &dp.row.as_ref().unwrap().row;
    assert_eq!((row.red_in_gate, row.green_alone, row.last.as_deref()), (3, 3, Some("2026-11-26")));
    let watch = line(&j, "ktest:sched.preempt.hook");
    assert!(watch.next.contains("Beobachtung wird Zeile"), "{}", watch.next);
    assert_eq!(watch.row.as_ref().unwrap().row.state, State::Open);
    let new = line(&j, "ktest:mm.new.load");
    assert!(new.next.contains("neue Zeile angelegt: Lane MM, fällig in Welle 60"), "{}", new.next);
    let real = line(&j, "ktest:mm.new.real");
    assert!(real.row.is_none() && real.is_new_and_always_red() && real.cause.contains("echt: allein 0 von 3"));
    let back = line(&j, "ktest:mm.compact.restore");
    assert_eq!(back.row.as_ref().unwrap().row.state, State::Regressed);
    assert!(back.next.contains("wieder rot"));
    assert!(matches!(line(&j, "step:ktest").red.role, Role::Collector(4)));
    assert!(line(&j, "step:drop-bounds").next.contains("Schritt einzeln"));
    assert_eq!(t.rows.len(), 4, "one new row, for the new load red only");
    assert!(j.verdict().is_err());
    assert_eq!(t.counted.as_deref(), Some(REDS));
}

/// The same gate judged again counts nothing twice and makes no second row; a gate whose own reds are all load reds is
/// green for the command, a known row that is red alone keeps it red.
#[test]
fn a_gate_judged_twice_counts_once() {
    let mut t = table();
    let all_green = [("dp.fbdev.shot", "pass"), ("sched.preempt.hook", "pass"), ("mm.new.load", "pass"), ("mm.new.real", "pass"), ("mm.compact.restore", "pass")];
    judge_once(&mut t, &all_green);
    let rows = t.rows.clone();
    let j = judge_once(&mut t, &all_green);
    assert!(j.counted_before);
    assert_eq!(t.rows.len(), rows.len());
    assert_eq!(t.rows[0].red_in_gate, rows[0].red_in_gate, "the gate is not counted again");
    let only_load = Judged { lines: j.lines.into_iter().filter(|l| !matches!(l.red.id, TestId::Step(_))).collect(), gone: vec![], counted_before: true };
    assert_eq!(only_load.verdict(), Ok(()));
    let mut t = table();
    let j = judge_once(&mut t, &[("dp.fbdev.shot", "fail")]);
    let dp = line(&j, "ktest:dp.fbdev.shot");
    assert!(dp.row.is_some() && !dp.is_load(), "a known row does not make a red alone a load red");
    assert!(j.verdict().is_err());
}

/// A red whose trials did not start is "not checked alone", never "real": no lane search, its own count in the verdict;
/// a red that was red alone once stays real, with its trials that did not run named.
#[test]
fn a_trial_that_did_not_start_is_not_run_never_red() {
    let mut t = table();
    let script = [("dp.fbdev.shot", "pass"), ("sched.preempt.hook", "pass"), ("mm.new.load", "pass"), ("mm.new.real", "error"), ("mm.compact.restore", "pass")];
    let j = judge_once(&mut t, &script);
    let l = line(&j, "ktest:mm.new.real");
    assert!(l.cause.starts_with("allein nicht geprüft: 3 von 3 Läufen nicht gestartet (xtask ktest mm.new.real startet nicht"), "{}", l.cause);
    assert!(!l.cause.contains("echt"), "{}", l.cause);
    assert!(!l.is_new_and_always_red() && l.next.contains("nicht geprüft"), "{}", l.next);
    assert_eq!(j.verdict(), Err("6 rot, davon 1 nicht nur unter Last und 1 allein nicht geprüft (nicht gestartet)".into()));
    let mixed = Line { trials: Some(Ok(vec![Trial::Red(None), Trial::NotStarted("startet nicht".into()), Trial::Green])), ..l.clone() };
    assert_eq!(crate::reds::report::cause(&mixed), "echt: allein 1 von 3 grün, 1 nicht gestartet (startet nicht)");
}

/// A run that started but holds no result of the red (a ktest boot that panicked or hung files its red under the boot,
/// not the test) is real by rule C1, never "not checked": without the split from a trial that did not start, this
/// red read "allein nicht geprüft" and the verdict did not count it as real.
#[test]
fn a_run_without_the_tests_result_is_real() {
    let mut t = table();
    let script = [("dp.fbdev.shot", "pass"), ("sched.preempt.hook", "pass"), ("mm.new.load", "pass"), ("mm.new.real", "none"), ("mm.compact.restore", "pass")];
    let j = judge_once(&mut t, &script);
    let l = line(&j, "ktest:mm.new.real");
    assert_eq!(l.cause, "echt: allein 0 von 3 grün, 3 ohne Ergebnis (kein Ergebnis von ktest:mm.new.real im Lauf allein)");
    assert!(!l.next.contains("nicht geprüft"), "{}", l.next);
    assert_eq!(j.verdict(), Err("6 rot, davon 2 nicht nur unter Last".into()));
}

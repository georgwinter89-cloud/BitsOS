//! Host tests of the rows' life cycle, with fake runs.
use super::*;
use crate::reds::table::Class;
use crate::testreg::id::TestId;

fn row(test: &str, pattern: &str, state: State) -> Row {
    let watch = state == State::Watch;
    Row {
        test: TestId::parse(test).unwrap(),
        pattern: pattern.into(),
        class: Class::Load,
        owner: "mm".into(),
        first: (!watch).then(|| "2026-11-01".into()),
        last: (!watch).then(|| "2026-11-01".into()),
        red_in_gate: 1,
        green_alone: 0,
        beside_load: 0,
        green_gates: 0,
        due: (!watch).then_some(60),
        state,
    }
}

fn r(id: &str, result: &str, message: Option<&str>, load1: Option<f64>) -> Rec {
    let mut x = crate::reds::derive::tests::rec(id, result, None, message);
    x.load1 = load1;
    x
}

fn run(id: &str, kind: RunKind, recs: Vec<Rec>) -> RunRecs {
    RunRecs { id: id.into(), kind, recs }
}

const T: &str = "ktest:mm.migrate.waiter_first";
const MSG: &str = "13 migrations ended while one call of the mapper ran";

/// Two gate runs count once each, the same runs again change nothing, and a red resets the green gates.
#[test]
fn counts_are_counted_once_and_a_red_resets_the_green_gates() {
    let mut t = Table { rows: vec![row(T, "migrations ended while", State::Open)], counted: None };
    let runs = [
        run("2026-11-27-100000-gate-1", RunKind::Gate, vec![r(T, "pass", None, None)]),
        run("2026-11-28-100000-gate-2", RunKind::Gate, vec![r(T, "pass", None, None)]),
    ];
    count(&mut t, &runs, 59).unwrap();
    assert_eq!((t.rows[0].green_gates, t.counted.as_deref()), (2, Some("2026-11-28-100000-gate-2")));
    count(&mut t, &runs, 59).unwrap();
    assert_eq!(t.rows[0].green_gates, 2, "a counted run is not counted again");
    let red = [run("2026-11-29-100000-gate-3", RunKind::Gate, vec![r(T, "fail", Some(MSG), None)])];
    count(&mut t, &red, 59).unwrap();
    let x = &t.rows[0];
    assert_eq!((x.green_gates, x.red_in_gate, x.last.as_deref(), x.first.as_deref()), (0, 2, Some("2026-11-29"), Some("2026-11-01")));
    // A red of the same test with another message is no red of this row, but the test was not green either.
    t.rows[0].green_gates = 2;
    count(&mut t, &[run("2026-11-30-100000-gate-4", RunKind::Gate, vec![r(T, "fail", Some("another cause"), None)])], 59).unwrap();
    assert_eq!((t.rows[0].green_gates, t.rows[0].red_in_gate, t.rows[0].last.as_deref()), (0, 2, Some("2026-11-29")));
    assert_eq!(date_of("2026-11-29-100000-gate-3").as_deref(), Some("2026-11-29"));
    assert_eq!(date_of("x"), None);
    assert_eq!(date_of("2026-13-29-100000-gate-3"), None);
}

/// A run whose id has no date stops the count before anything is counted: the mark stays, no row changes.
#[test]
fn a_run_without_a_date_counts_nothing() {
    let mut t = Table { rows: vec![row(T, "migrations ended while", State::Open)], counted: None };
    let runs = [
        run("2026-11-27-100000-gate-1", RunKind::Gate, vec![r(T, "pass", None, None)]),
        run("gate-without-date", RunKind::Gate, vec![r(T, "pass", None, None)]),
    ];
    assert!(count(&mut t, &runs, 59).unwrap_err().contains("gate-without-date"));
    assert_eq!((t.rows[0].green_gates, t.counted.as_deref()), (0, None));
}

/// Rule C1's proof needs its beside-load half: 5 quiet greens alone leave the row open, so do 2 beside load more; the
/// third beside load proves it.
#[test]
fn quiet_greens_alone_prove_nothing_without_load() {
    let mut t = Table { rows: vec![row(T, "migrations ended while", State::Open)], counted: None };
    let quiet: Vec<Rec> = (0..5).map(|_| r(T, "pass", None, Some(BESIDE_LOAD - 0.5))).collect();
    count(&mut t, &[run("2026-11-27-100000-reds-1", RunKind::Reds, quiet)], 59).unwrap();
    assert_eq!((t.rows[0].state, t.rows[0].green_alone, t.rows[0].beside_load), (State::Open, 5, 0));
    let loaded = |n: usize| (0..n).map(|_| r(T, "pass", None, Some(BESIDE_LOAD))).collect::<Vec<Rec>>();
    count(&mut t, &[run("2026-11-27-110000-reds-2", RunKind::Reds, loaded(2))], 59).unwrap();
    assert_eq!((t.rows[0].state, t.rows[0].beside_load), (State::Open, 2));
    count(&mut t, &[run("2026-11-27-120000-reds-3", RunKind::Reds, loaded(1))], 59).unwrap();
    assert_eq!((t.rows[0].state, t.rows[0].green_alone, t.rows[0].beside_load), (State::Proven, 8, 3));
}

/// Open to proven at 5 green alone and 3 beside load, to closed after 3 green gates; a later red with the same
/// pattern gives regressed, with its counts kept and no new row.
#[test]
fn the_life_of_a_row_from_open_to_closed_and_back() {
    let mut t = Table { rows: vec![row(T, "migrations ended while", State::Open)], counted: None };
    let alone: Vec<Rec> = [1.0, 2.0, 12.0, 15.0, 30.0].iter().map(|l| r(T, "pass", None, Some(*l))).collect();
    count(&mut t, &[run("2026-11-27-100000-ktest-1", RunKind::Ktest, alone.clone()[..4].to_vec())], 59).unwrap();
    assert_eq!((t.rows[0].state, t.rows[0].green_alone, t.rows[0].beside_load), (State::Open, 4, 2));
    count(&mut t, &[run("2026-11-27-110000-reds-1", RunKind::Reds, alone[4..].to_vec())], 59).unwrap();
    assert_eq!((t.rows[0].state, t.rows[0].beside_load), (State::Proven, 3));
    let gates: Vec<RunRecs> = (1..=3).map(|i| run(&format!("2026-11-28-10000{i}-gate-{i}"), RunKind::Gate, vec![r(T, "pass", None, None)])).collect();
    count(&mut t, &gates[..2], 59).unwrap();
    assert_eq!(t.rows[0].state, State::Proven);
    count(&mut t, &gates, 59).unwrap();
    assert_eq!(t.rows[0].state, State::Closed);
    count(&mut t, &[run("2026-12-01-100000-gate-9", RunKind::Gate, vec![r(T, "fail", Some(MSG), None)])], 60).unwrap();
    assert_eq!((t.rows.len(), t.rows[0].state, t.rows[0].red_in_gate), (1, State::Regressed, 2));
    // A red alone resets the proof.
    t.rows[0].green_alone = 4;
    count(&mut t, &[run("2026-12-02-100000-ktest-2", RunKind::Ktest, vec![r(T, "fail", Some(MSG), None), r(T, "pass", None, Some(20.0))])], 60).unwrap();
    assert_eq!((t.rows[0].green_alone, t.rows[0].beside_load, t.rows[0].state), (1, 1, State::Regressed));
}

/// A watch row's first red in a gate makes it open with the message's pattern and the next wave due; a watch row green
/// in `WATCH_GATES` gates goes; an alone red does not wake a watch row.
#[test]
fn a_watch_row_opens_at_its_first_red_or_goes() {
    let w = "ktest:sched.preempt.hook";
    let mut t = Table { rows: vec![row(w, "*", State::Watch), row("ktest:mm.tlb.idle_storm", "*", State::Watch)], counted: None };
    count(&mut t, &[run("2026-11-27-090000-ktest-1", RunKind::Ktest, vec![r(w, "fail", Some("x"), None)])], 59).unwrap();
    assert_eq!(t.rows[0].state, State::Watch);
    count(&mut t, &[run("2026-11-27-100000-gate-1", RunKind::Gate, vec![r(w, "fail", Some("a pending reschedule did not preempt (smp_ktests.rs:578)"), None)])], 59).unwrap();
    let x = &t.rows[0];
    assert_eq!((x.state, x.due, x.pattern.as_str()), (State::Open, Some(60), "a pending reschedule did not preempt (smp_ktests.rs:*)"));
    assert_eq!((x.first.as_deref(), x.last.as_deref(), x.red_in_gate), (Some("2026-11-27"), Some("2026-11-27"), 2));
    let gates: Vec<RunRecs> =
        (0..WATCH_GATES).map(|i| run(&format!("2026-11-28-1000{i:02}-gate-{i}"), RunKind::Gate, vec![r("ktest:mm.tlb.idle_storm", "pass", None, None)])).collect();
    count(&mut t, &gates[..WATCH_GATES as usize - 1], 59).unwrap();
    assert!(drop_quiet_watch(&mut t).is_empty() && t.rows.len() == 2);
    count(&mut t, &gates, 59).unwrap();
    let gone = drop_quiet_watch(&mut t);
    assert_eq!((gone.len(), t.rows.len()), (1, 1));
    assert_eq!(gone[0].test.to_string(), "ktest:mm.tlb.idle_storm");
}

/// Of two rows of one test, a red counts in the one whose pattern it matches.
#[test]
fn a_red_counts_in_the_row_its_message_matches() {
    let s = "scenario:rb/60-reboot-park";
    let mut t = Table { rows: vec![row(s, "a loss marker", State::Open), row(s, "kernel start(s), wanted 2", State::Open)], counted: None };
    count(&mut t, &[run("2026-11-27-100000-gate-1", RunKind::Gate, vec![r(s, "fail", Some("FAIL platform reboot: 1 kernel start(s), wanted 2"), None)])], 59).unwrap();
    assert_eq!((t.rows[0].red_in_gate, t.rows[1].red_in_gate), (1, 2));
}

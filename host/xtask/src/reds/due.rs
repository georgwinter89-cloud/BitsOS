//! What the rows owe: the overdue rows the desk passes to the next wave as a KR item, and the tests of the open load
//! rows the gate's quiet phase runs alone at its end.
use super::table::{Class, Row};
use crate::testreg::id::TestId;
use crate::testreg::json::Obj;
use std::collections::BTreeSet;

/// The rows whose red still waits for its fix in wave `wave` or after it was due: open or regressed, due in `wave` or
/// earlier (`wave` is the wave whose gate ran; its KR item did not close them).
pub fn overdue(rows: &[Row], wave: u32) -> Vec<&Row> {
    rows.iter().filter(|r| r.state.is_open() && r.due.is_some_and(|d| d <= wave)).collect()
}

/// One overdue row as a JSON line: test, class, owner, due, pattern.
pub fn json_line(r: &Row) -> String {
    let due = r.due.map(|d| format!("W{d}"));
    Obj::default()
        .s("test", Some(&r.test.to_string()))
        .s("class", Some(r.class.word()))
        .s("owner", Some(&r.owner))
        .s("due", due.as_deref())
        .s("pattern", Some(&r.pattern))
        .line()
}

/// The tests of the open or regressed load rows, sorted, each once.
pub fn open_load(rows: &[Row]) -> BTreeSet<TestId> {
    rows.iter().filter(|r| r.class == Class::Load && r.state.is_open()).map(|r| r.test.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi_diff::Json;
    use crate::reds::table::State;

    fn row(test: &str, class: Class, state: State, due: Option<u32>) -> Row {
        Row {
            test: TestId::parse(test).unwrap(),
            pattern: "a \"q\" | b".into(),
            class,
            owner: "mm".into(),
            first: Some("2026-11-26".into()),
            last: Some("2026-11-26".into()),
            red_in_gate: 1,
            green_alone: 0,
            beside_load: 0,
            green_gates: 0,
            due,
            state,
        }
    }

    /// Only open and regressed rows due in the judged wave or earlier are overdue, and each reads back as one JSON
    /// object with its five fields.
    #[test]
    fn overdue_rows_are_open_and_due_and_read_back() {
        let rows = [
            row("ktest:a.due", Class::Load, State::Open, Some(59)),
            row("ktest:b.later", Class::Load, State::Open, Some(60)),
            row("ktest:c.back", Class::Race, State::Regressed, Some(58)),
            row("ktest:d.proven", Class::Load, State::Proven, Some(50)),
            row("ktest:e.closed", Class::Load, State::Closed, Some(50)),
        ];
        let o: Vec<String> = overdue(&rows, 59).iter().map(|r| r.test.to_string()).collect();
        assert_eq!(o, ["ktest:a.due", "ktest:c.back"]);
        let l = json_line(&rows[2]);
        assert!(l.ends_with("}\n") && l.matches('\n').count() == 1);
        let j = Json::parse(l.trim_end()).unwrap();
        let get = |k: &str| j.get(k).and_then(Json::as_str).map(String::from);
        assert_eq!(get("test").as_deref(), Some("ktest:c.back"));
        assert_eq!((get("class").as_deref(), get("owner").as_deref(), get("due").as_deref()), (Some("race"), Some("mm"), Some("W58")));
        assert_eq!(get("pattern").as_deref(), Some("a \"q\" | b"));
    }

    /// The quiet phase gets the tests of open or regressed load rows, each once, sorted.
    #[test]
    fn the_quiet_phase_gets_the_open_load_rows() {
        let rows = [
            row("scenario:rb/60-reboot-park", Class::Load, State::Open, Some(60)),
            row("scenario:rb/60-reboot-park", Class::Load, State::Regressed, Some(60)),
            row("ktest:dp.fbdev.shot", Class::Load, State::Open, Some(60)),
            row("scenario:nv/43-boot-nvme", Class::Race, State::Open, Some(60)),
            row("ktest:mm.tlb.idle_storm", Class::Load, State::Watch, None),
            row("ktest:z.proven", Class::Load, State::Proven, Some(60)),
        ];
        let v: Vec<String> = open_load(&rows).iter().map(|t| t.to_string()).collect();
        assert_eq!(v, ["ktest:dp.fbdev.shot", "scenario:rb/60-reboot-park"]);
    }
}

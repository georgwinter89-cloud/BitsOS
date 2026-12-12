//! The rows' counts, dates and states from the runs' records. Every run newer than the table's `Counted through:` is
//! counted once, oldest first, and then is the new mark, so the same run counted twice changes nothing.
//!
//! A gate run (`RunKind::is_gate`): a red of the row's test whose message the row's pattern matches (and no earlier
//! row of that test) adds one to "Red in gate" and sets "Last seen"; any red of the test sets "Green gates", "Green
//! alone" and "Beside load" to 0; a green test adds a green gate. A watch row's first red in a gate makes it open,
//! its pattern taken from the message and due in the next wave; a proven or closed row red again is regressed. An
//! alone run: each green adds one to "Green alone" (and to "Beside load" at the host load `BESIDE_LOAD` or more), each
//! red sets both to 0 (and reopens a proven or closed row whose pattern it matches). Then: open or regressed with the
//! proof of rule C1 is proven; proven with `CLOSE_GATES` green gates is closed. A watch row green in `WATCH_GATES`
//! gates goes.
use super::matching::{pattern_of, row_for};
use super::table::{Row, State, Table};
use crate::testreg::record::{Outcome, RunKind};
use crate::testreg::views::Rec;

/// "Beside load": the host's 1-minute load at the test's end, at least half this host's 20 threads (the W53 KR runs
/// beside the lane's other QEMUs met 45).
pub const BESIDE_LOAD: f64 = 10.0;
/// Rule C1's proof: green alone this often since the last red, so many of them beside load.
pub const PROOF_ALONE: u32 = 5;
pub const PROOF_LOAD: u32 = 3;
/// Green gates in a row that close a proven row.
pub const CLOSE_GATES: u32 = 3;
/// Green gates in a row after which a watch row goes.
pub const WATCH_GATES: u32 = 10;

/// One run's test records.
pub struct RunRecs {
    pub id: String,
    pub kind: RunKind,
    pub recs: Vec<Rec>,
}

/// `yyyy-mm-dd` of a run id (`2026-11-26-183012-gate-1234`).
pub fn date_of(run: &str) -> Option<String> {
    run.get(..10).filter(|d| super::table::is_date(d)).map(String::from)
}

fn settle(r: &mut Row) {
    if r.state.is_open() && r.green_alone >= PROOF_ALONE && r.beside_load >= PROOF_LOAD {
        r.state = State::Proven;
    }
    if r.state == State::Proven && r.green_gates >= CLOSE_GATES {
        r.state = State::Closed;
    }
}

fn reset(r: &mut Row) {
    (r.green_gates, r.green_alone, r.beside_load) = (0, 0, 0);
}

/// Counts one gate run into row `i` of `rows`.
fn gate(rows: &mut [Row], i: usize, mine: &[&Rec], date: &str, wave: u32) {
    let reds: Vec<&&Rec> = mine.iter().filter(|r| r.result == Outcome::Fail).collect();
    if reds.is_empty() {
        if mine.iter().any(|r| r.result == Outcome::Pass) {
            rows[i].green_gates += 1;
        }
        return;
    }
    let hit = reds.iter().find(|r| row_for(rows, &rows[i].test, r.message.as_deref()) == Some(i));
    let row = &mut rows[i];
    reset(row);
    let Some(hit) = hit else { return };
    row.red_in_gate += 1;
    row.last = Some(date.to_string());
    row.first.get_or_insert_with(|| date.to_string());
    match row.state {
        State::Watch => {
            if row.pattern == "*" {
                row.pattern = pattern_of(hit.message.as_deref());
            }
            (row.state, row.due) = (State::Open, Some(wave + 1));
        }
        State::Proven | State::Closed => row.state = State::Regressed,
        State::Open | State::Regressed => {}
    }
}

/// Counts one alone run into row `i`.
fn alone(rows: &mut [Row], i: usize, mine: &[&Rec]) {
    for r in mine {
        let matched = r.result == Outcome::Fail && row_for(rows, &rows[i].test, r.message.as_deref()) == Some(i);
        let row = &mut rows[i];
        match r.result {
            Outcome::Pass => {
                row.green_alone += 1;
                if r.load1.is_some_and(|l| l >= BESIDE_LOAD) {
                    row.beside_load += 1;
                }
            }
            Outcome::Fail => {
                (row.green_alone, row.beside_load) = (0, 0);
                if matched && matches!(row.state, State::Proven | State::Closed) {
                    row.state = State::Regressed;
                }
            }
            Outcome::Ignored => {}
        }
    }
}

/// Counts every run of `runs` newer than the table's mark into its rows, oldest first; `wave` is the wave whose gate
/// is judged (a watch row that turns open is due in the next). The rows keep their places. A run whose id has no date
/// is an error before anything is counted: the runners name every run by its start, so the id is not one of theirs.
pub fn count(t: &mut Table, runs: &[RunRecs], wave: u32) -> Result<(), String> {
    let mut todo: Vec<(&RunRecs, String)> = Vec::new();
    for run in runs.iter().filter(|r| t.counted.as_ref().is_none_or(|c| r.id > *c)) {
        todo.push((run, date_of(&run.id).ok_or_else(|| format!("run {}: no date in its name, nothing counted", run.id))?));
    }
    todo.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    for (run, date) in todo {
        for i in 0..t.rows.len() {
            let key = t.rows[i].test.to_string();
            let mine: Vec<&Rec> = run.recs.iter().filter(|r| r.id == key).collect();
            if mine.is_empty() {
                continue;
            }
            if run.kind.is_gate() {
                gate(&mut t.rows, i, &mine, &date, wave);
            } else {
                alone(&mut t.rows, i, &mine);
            }
            settle(&mut t.rows[i]);
        }
        t.counted = Some(run.id.clone());
    }
    Ok(())
}

/// Takes out the watch rows green in `WATCH_GATES` gates in a row; returns them.
pub fn drop_quiet_watch(t: &mut Table) -> Vec<Row> {
    let (gone, kept): (Vec<Row>, Vec<Row>) = std::mem::take(&mut t.rows).into_iter().partition(|r| r.state == State::Watch && r.green_gates >= WATCH_GATES);
    t.rows = kept;
    gone
}

#[cfg(test)]
#[path = "life_tests.rs"]
mod tests;

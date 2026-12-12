//! One gate run judged: its reds with their roles, each own red's rule C1 trials, its row (matched, made new for a new
//! load red, or none), the rows counted, and per red the cause and what happens next in plain German. A row only
//! labels: the verdict comes from the reds and their trials alone, never from a row.
use super::derive::{Red, Role};
use super::life::{self, RunRecs};
use super::matching::{pattern_of, row_for};
use super::rerun::{self, Runner, Trial};
use super::table::{Class, Row, State, Table};
use crate::testreg::id::TestId;

/// A red's row after counting, with its state before (none: this run made it).
#[derive(Clone, Debug, PartialEq)]
pub struct RowNow {
    pub row: Row,
    pub before: Option<State>,
}

/// One red as Georg's table shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub red: Red,
    /// Its trials alone, or why it did not run alone; `None` for a collector or a red that follows from another.
    pub trials: Option<Result<Vec<Trial>, String>>,
    /// Its row in the table after counting.
    pub row: Option<RowNow>,
    /// Why a new load red got no row: its test has no owner lane.
    pub no_owner: Option<String>,
    pub cause: String,
    pub next: String,
}

impl Line {
    /// An own red whose rule C1 trials were green 3 of 3.
    pub fn is_load(&self) -> bool {
        matches!(&self.trials, Some(Ok(t)) if rerun::is_load(t))
    }

    /// A new red, red in every trial alone: the lane search's case.
    pub fn is_new_and_always_red(&self) -> bool {
        self.row.is_none() && matches!(&self.trials, Some(Ok(t)) if t.iter().all(|t| matches!(t, Trial::Red(_))))
    }

    /// A red that counts in the verdict: an own one (collectors and derived reds count through the reds they list or
    /// follow from).
    pub fn is_own(&self) -> bool {
        self.red.role == Role::Own
    }
}

pub struct Judged {
    pub lines: Vec<Line>,
    /// Watch rows that went: green in `life::WATCH_GATES` gates in a row.
    pub gone: Vec<Row>,
    /// Whether the gate run was counted already (its id at or below the table's mark): its counts did not change.
    pub counted_before: bool,
}

impl Judged {
    /// Green only when every own red is a load red by rule C1 (no row changes this). A red whose trials were green or
    /// did not start is counted apart: rule C1 has no verdict on it.
    pub fn verdict(&self) -> Result<(), String> {
        let own: Vec<&Line> = self.lines.iter().filter(|l| l.is_own()).collect();
        let unproven = own.iter().filter(|l| matches!(&l.trials, Some(Ok(t)) if rerun::unproven(t))).count();
        let real = own.iter().filter(|l| !l.is_load()).count() - unproven;
        match (real, unproven) {
            (0, 0) => {
                if !own.is_empty() {
                    eprintln!("reds: {} rot, alle nur unter Last (allein 3 von 3 grün); das Gate bleibt rot", own.len());
                }
                Ok(())
            }
            (_, 0) => Err(format!("{} rot, davon {real} nicht nur unter Last", own.len())),
            _ => Err(format!("{} rot, davon {real} nicht nur unter Last und {unproven} allein nicht geprüft (nicht gestartet)", own.len())),
        }
    }
}

/// Judges the gate run `gate`: runs its own reds alone through `runner`, gives a new load red a row, and counts into
/// `t` every run of `history`, the gate and the runs the trials wrote. `owner` names a new row's lane.
pub fn judge(
    t: &mut Table,
    gate: &RunRecs,
    history: &[RunRecs],
    runner: &mut dyn Runner,
    wave: u32,
    owner: &dyn Fn(&TestId) -> Result<String, String>,
) -> Result<Judged, String> {
    let reds = super::derive::reds(&gate.recs)?;
    let own: Vec<&Red> = reds.iter().filter(|r| r.role == Role::Own).collect();
    let mut trials = rerun::trials(&own, runner).into_iter();
    let counted_before = t.counted.as_ref().is_some_and(|c| gate.id <= *c);
    let date = life::date_of(&gate.id).ok_or_else(|| format!("run {}: no date in its name", gate.id))?;
    let mut lines = Vec::new();
    let mut at: Vec<(Option<usize>, Option<State>)> = Vec::new();
    for red in &reds {
        let tr = (red.role == Role::Own).then(|| trials.next().expect("one result per own red"));
        let mut row = row_for(&t.rows, &red.id, red.message.as_deref());
        let mut before = row.map(|i| t.rows[i].state);
        let load = matches!(&tr, Some(Ok(x)) if rerun::is_load(x));
        let mut no_owner = None;
        if row.is_none() && load && !counted_before {
            match owner(&red.id) {
                Ok(o) => {
                    t.rows.push(new_row(red, o, &date, wave));
                    (row, before) = (Some(t.rows.len() - 1), None);
                }
                Err(e) => no_owner = Some(e),
            }
        }
        at.push((row, before));
        lines.push(Line { red: red.clone(), trials: tr, row: None, no_owner, cause: String::new(), next: String::new() });
    }
    let mut runs: Vec<RunRecs> = runner.written()?;
    runs.extend(history.iter().map(|r| RunRecs { id: r.id.clone(), kind: r.kind, recs: r.recs.clone() }));
    runs.push(RunRecs { id: gate.id.clone(), kind: gate.kind, recs: gate.recs.clone() });
    runs.sort_by(|a, b| a.id.cmp(&b.id));
    runs.dedup_by(|a, b| a.id == b.id);
    life::count(t, &runs, wave)?;
    for (l, (row, before)) in lines.iter_mut().zip(at) {
        l.row = row.map(|i| RowNow { row: t.rows[i].clone(), before });
        l.cause = super::report::cause(l);
        l.next = super::report::next(l, wave);
    }
    let gone = life::drop_quiet_watch(t);
    Ok(Judged { lines, gone, counted_before })
}

fn new_row(red: &Red, owner: String, date: &str, wave: u32) -> Row {
    Row {
        test: red.id.clone(),
        pattern: pattern_of(red.message.as_deref()),
        class: Class::Load,
        owner,
        first: Some(date.to_string()),
        last: Some(date.to_string()),
        red_in_gate: 0,
        green_alone: 0,
        beside_load: 0,
        green_gates: 0,
        due: Some(wave + 1),
        state: State::Open,
    }
}

#[cfg(test)]
#[path = "judge_tests.rs"]
mod tests;

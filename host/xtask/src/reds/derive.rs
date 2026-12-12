//! Which reds of a run are its own and which follow from another: a step whose red tests are in the run too, and
//! whose message says nothing but that its tests failed, is a collector of them (the tests are the reds); the
//! ledger's red follows from the boots whose tests it missed; a build step's "the build failed" follows from an
//! earlier step whose build failed (W51: a full disk failed the measure build, then the warnings' builds). Only by
//! the records' identities, steps and messages. A scenario is never a collector: its script's own RED lines do not
//! say which of its boot's tests they mean, so it runs alone itself (with the ktests of its boot, in one run).
use crate::suite::host_steps::HOST_STEPS;
use crate::testreg::id::TestId;
use crate::testreg::record::{CUT_MARK, Outcome};
use crate::testreg::views::Rec;

#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    Own,
    /// A step or scenario whose red tests are listed themselves: how many.
    Collector(usize),
    /// Follows from these reds (their identities).
    Follows(Vec<TestId>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Red {
    pub id: TestId,
    pub message: Option<String>,
    pub step: Option<String>,
    pub role: Role,
}

/// Steps whose red can follow from an earlier failed build, and the words that say a build failed.
const BUILD_STEPS: &[&str] = &["measure build", "warnings"];
const BUILD_FAILED: &[&str] = &["the build failed", "failed (exit status", "error[", "No space left"];

/// Whether the step `name`'s red `message` says nothing but that the tests of it in `children` failed: a ktest boot
/// step's plain red (`ktest::RED`, no boot of it red itself), a host step's libtest failure with no binary that died
/// (`hostrun::tests_failed`), a step of scenarios whose red lists only scripts (`<folder>/<script>: ...`, joined by
/// "; ") that are red themselves. A message cut to its record's size says too little to tell.
fn only_tests_failed(name: &str, message: &str, children: &[&Red]) -> bool {
    if message.ends_with(CUT_MARK) {
        return false;
    }
    if crate::suite::boot_opts_for(name).is_some() {
        return message == crate::ktest::RED;
    }
    if children.iter().all(|c| matches!(c.id, TestId::Scenario { .. })) {
        let red_script = |part: &str| {
            children.iter().any(|c| matches!(&c.id, TestId::Scenario { folder, script } if part.starts_with(&format!("{folder}/{script}: "))))
        };
        return message.split("; ").all(red_script);
    }
    HOST_STEPS.iter().any(|h| h.name == name && message == crate::testreg::hostrun::tests_failed(h.what))
}

fn build_failed(m: Option<&str>) -> bool {
    m.is_some_and(|m| BUILD_FAILED.iter().any(|w| m.contains(w)))
}

/// The ledger's missed tests: `N test(s) ran in no run: a.b (run x/y), c.d` gives each name with its run; a message
/// cut to its record's size gives none (the names it lost may have no cause).
pub fn ledger_names(message: &str) -> Option<Vec<(String, Option<String>)>> {
    if message.ends_with(CUT_MARK) {
        return None;
    }
    let (_, list) = message.split_once(" ran in no run: ")?;
    Some(
        list.split(", ")
            .map(|n| match n.split_once(" (run ") {
                Some((name, run)) => (name.to_string(), Some(run.trim_end_matches(')').to_string())),
                None => (n.to_string(), None),
            })
            .collect(),
    )
}

/// The reds of one run's records, in their order, each with its role. A record whose identity does not read is an
/// error: the runners write only the register's form.
pub fn reds(recs: &[Rec]) -> Result<Vec<Red>, String> {
    let mut out = Vec::new();
    for r in recs.iter().filter(|r| r.result == Outcome::Fail) {
        out.push(Red { id: TestId::parse(&r.id)?, message: r.message.clone(), step: r.step.clone(), role: Role::Own });
    }
    for i in 0..out.len() {
        let (TestId::Step(name), Some(m)) = (&out[i].id, out[i].message.as_deref()) else { continue };
        let children: Vec<&Red> = out.iter().enumerate().filter(|(j, c)| *j != i && c.step.as_deref() == Some(name)).map(|(_, c)| c).collect();
        if !children.is_empty() && only_tests_failed(name, m, &children) {
            out[i].role = Role::Collector(children.len());
        }
    }
    for i in 0..out.len() {
        if out[i].role != Role::Own {
            continue;
        }
        let earlier = &out[..i];
        let from = match &out[i].id {
            TestId::Step(n) if n == "ledger" => out[i].message.as_deref().and_then(|m| ledger_follows(m, earlier)),
            TestId::Step(n) if BUILD_STEPS.contains(&n.as_str()) && build_failed(out[i].message.as_deref()) => earlier
                .iter()
                .find(|e| matches!(e.id, TestId::Step(_)) && e.role == Role::Own && build_failed(e.message.as_deref()))
                .map(|e| vec![e.id.clone()]),
            _ => None,
        };
        if let Some(f) = from {
            out[i].role = Role::Follows(f);
        }
    }
    Ok(out)
}

/// The reds a ledger red follows from: each missed test's scenario, or a ktest boot step red by itself (not only by
/// its tests: those ran) for a test of no run; `None` when one missed test has no earlier red to explain it (the
/// ledger's red is its own).
fn ledger_follows(message: &str, earlier: &[Red]) -> Option<Vec<TestId>> {
    let mut from: Vec<TestId> = Vec::new();
    for (_, run) in ledger_names(message)? {
        let cause = earlier.iter().find(|e| match (&run, &e.id) {
            (Some(run), TestId::Scenario { folder, script }) => *run == format!("{folder}/{script}"),
            (None, TestId::Step(s)) => crate::suite::boot_opts_for(s).is_some() && e.role == Role::Own,
            _ => false,
        })?;
        if !from.contains(&cause.id) {
            from.push(cause.id.clone());
        }
    }
    (!from.is_empty()).then_some(from)
}

#[cfg(test)]
#[path = "derive_tests.rs"]
pub(super) mod tests;

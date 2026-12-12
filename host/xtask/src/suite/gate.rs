//! The gate's steps in their order (`cargo xtask test`, and `fullrun` before its other scripts): part A without QEMU
//! (suite/part_a.rs: source checks, host tests, host scripts, the register, the measure build, the warnings), then
//! part B with QEMU (the ktest boots, the scenarios their classes name, the ledger).
use super::*;
use crate::testreg::id::TestId;
use crate::testreg::record::{Outcome, Run, TestRec};

/// The steps of one gate run; in an interim run it leaves out what `host/tests/stable.txt` lists.
pub(super) struct Gate<'a> {
    pub(super) root: &'a Path,
    pub(super) res: Vec<(String, bool)>,
    pub(super) interim: Option<Interim>,
    /// Whether the "sysroot" step ran (it runs once, before the first step that needs it).
    sysroot_done: bool,
    build_sysroot: fn(&Path) -> Result<(), String>,
    /// Where each step's and test's result is recorded (none: the run file could not be made, reported).
    pub(super) rec: Option<Run>,
    /// The gate's start: the scenario lines name their start against it.
    pub(super) t0: Instant,
}

impl<'a> Gate<'a> {
    pub(super) fn new(root: &'a Path, interim: Option<Interim>, rec: Option<Run>, t0: Instant) -> Gate<'a> {
        let build_sysroot = |r: &Path| crate::abi_diff::sysroot(r).map(|_| ());
        Gate { root, res: Vec::new(), interim, sysroot_done: false, build_sysroot, rec, t0 }
    }

    /// Whether step `name` runs (an interim run leaves the listed ones out).
    pub(super) fn wants(&mut self, name: &str) -> bool {
        !self.interim.as_mut().is_some_and(|i| i.leaves_step(name))
    }

    pub(super) fn step(&mut self, name: &str, f: impl FnOnce() -> Result<(), String>) {
        if !self.wants(name) {
            return;
        }
        let t = Instant::now();
        let r = f();
        self.ended(name, t.elapsed(), r);
    }

    /// A step's end, also of one whose jobs ran beside others (part A's host tests and measure build, part B's boots
    /// and scripts): its line, its record (with its red as the message) and its place in the summary.
    pub(super) fn ended(&mut self, name: &str, secs: Duration, r: Result<(), String>) {
        // What an interim run saves is measured from these lines (host/tests/README.md "Interim runs"); the load
        // follows the seconds.
        let load = crate::testreg::record::loadavg();
        println!("xtask: step {name}: {} s (host load {})", secs.as_secs(), crate::testreg::record::load_text(load));
        if let Some(run) = &self.rec {
            let mut t = TestRec::new(TestId::Step(name.to_string()), if r.is_ok() { Outcome::Pass } else { Outcome::Fail });
            (t.secs, t.step, t.message) = (Some(secs.as_secs_f64()), Some(name.to_string()), r.as_ref().err().cloned());
            run.test(&t);
        }
        step(name, r, &mut self.res);
    }

    /// L7-RESTE-AB 4: the "sysroot" step, once, before the first step whose image needs it (a fresh worktree has none).
    pub(super) fn ensure_sysroot(&mut self) {
        if !self.sysroot_done {
            self.sysroot_done = true;
            let build = self.build_sysroot;
            let root = self.root;
            self.step("sysroot", || build(root));
        }
    }

    /// A test script as a step; first the sysroot when the script builds or boots V2.
    pub(super) fn script(&mut self, name: &str, w: &mut Command, script: &str) {
        if crate::sysroot_need::needs_sysroot(self.root, &self.root.join(script)) {
            self.ensure_sysroot();
        }
        self.step(name, || run_status(w, script));
    }

    /// A boot of step `step` as this run starts it: its records name the step, an interim run takes its stable names
    /// out (or leaves the boot out when nothing else is left).
    pub(super) fn boot(&mut self, step: &str, mut o: ktest::KtestOpts) -> Option<ktest::KtestOpts> {
        o.results = self.rec.clone().map(|r| (r, step.to_string()));
        match self.interim.as_mut() {
            Some(i) => i.boot(&o.name.clone(), o),
            None => Some(o),
        }
    }

    pub(super) fn finish(&self) -> Result<(), String> {
        summary_line(&self.res, self.interim.as_ref().map(Interim::line).as_deref())
    }
}

/// The gate, with the scenario scripts it ran (fullrun runs the others): part A (suite/part_a.rs), then part B
/// (suite/part_b.rs), as `GATE_STEPS` orders their steps. The step names are what the summary prints, the ledger and
/// `stable.txt` count.
pub(super) fn run_test_scripts(root: &Path, interim: Option<Interim>, rec: Option<Run>, t0: Instant) -> (Result<(), String>, BTreeSet<String>) {
    let mut gate = Gate::new(root, interim, rec, t0);
    let mut ran_scripts = BTreeSet::new();
    super::part_a::run_part_a(&mut gate);
    super::part_b::part_b(&mut gate, &mut ran_scripts);
    (gate.finish(), ran_scripts)
}

#[cfg(test)]
#[path = "../suite_sysroot_tests.rs"]
mod sysroot_tests;

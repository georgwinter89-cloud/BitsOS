//! Part A of the gate, everything without QEMU (DECISIONS 26.11.2026: the integrator runs it right after the merge,
//! `cargo xtask test-host`): the source checks first, the host tests' binaries side by side with the measure build
//! beside their builds, the host scripts, the register, the warnings. And `cargo xtask precheck`: the gate's own
//! checks that run no test, through the same table (`host_steps::precheck_checks`).
use super::gate::Gate;
use super::host_steps::{REGISTER, SCRIPT_STEPS, SOURCE_CHECKS, ScriptHow, WARNINGS, precheck_checks};
use super::*;

/// Part A in `GATE_STEPS`' order.
pub(super) fn run_part_a(gate: &mut Gate) {
    let root = gate.root;
    for c in SOURCE_CHECKS {
        gate.step(c.name, || (c.run)(root));
    }
    super::hostphase::host_phase(gate);
    host_script_steps(gate);
    gate.step(REGISTER.name, || (REGISTER.run)(root));
    gate.step(WARNINGS.name, || (WARNINGS.run)(root));
}

/// `bash <script>` from the repo with its run folder, cargo's target folder and no display (the steps that use the
/// host's tools on fake trees).
fn bash_script(root: &Path, script: &str, run: &Path) -> Command {
    let mut w = Command::new("bash");
    w.current_dir(root)
        .arg(script)
        .env("BITSOS_ROOT", root)
        .env("BITSOS_RUN_DIR", run)
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY");
    w
}

/// The script steps that need no QEMU (their table: suite/host_steps.rs `SCRIPT_STEPS`).
fn host_script_steps(gate: &mut Gate) {
    let root = gate.root;
    for st in SCRIPT_STEPS {
        let run = root.join("target/xtask/runs").join(st.run);
        let mut w = match st.how {
            ScriptHow::Bash { clear } => {
                if clear && let Err(e) = clear_dir(&run) {
                    gate.step(st.name, || Err(e));
                    continue;
                }
                bash_script(root, st.script, &run)
            }
            ScriptHow::BashBare => {
                let mut w = Command::new("bash");
                w.current_dir(root).arg(st.script).env("BITSOS_ROOT", root).env("BITSOS_RUN_DIR", &run);
                w
            }
            ScriptHow::Python => {
                let mut w = Command::new("python3");
                w.current_dir(root).args(["-I", st.script]).arg(Path::new("target/xtask/runs").join(st.run));
                w
            }
        };
        gate.script(st.name, &mut w, st.script);
    }
}

/// `xtask test-host`: part A alone, one run of records, the gate's summary line.
pub fn cmd_test_host(root: &Path, mut a: Args) -> Result<(), String> {
    crate::buildlint::take_base(&mut a)?;
    a.positionals()?;
    let mut gate = Gate::new(root, None, Run::open(root, RunKind::Gate), Instant::now());
    run_part_a(&mut gate);
    println!("xtask: part A only; part B (cargo xtask test-qemu, on a quiet host) runs: {}", super::part_b::steps().join(", "));
    gate.finish()
}

/// `xtask precheck`: the source checks, the measure build, the test register's lints and the warnings of every build
/// the gate makes, as the gate runs them; no test runs and nothing is recorded. Its last line is the gate's summary (`GREEN: ...` or `RED: ...`).
pub fn cmd_precheck(root: &Path, mut a: Args) -> Result<(), String> {
    crate::buildlint::take_base(&mut a)?;
    a.positionals()?;
    let mut gate = Gate::new(root, None, None, Instant::now());
    for c in precheck_checks() {
        gate.step(c.name, || (c.run)(root));
    }
    gate.finish()
}

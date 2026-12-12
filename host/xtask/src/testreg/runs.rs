//! The fixed runs a test belongs to, and how a ktest's class names them. The class rule's homes are
//! `ktest::Class::runs_here` and `on_machine` (checked against them below over `Class::ALL`, as the ledger's reading
//! is); which Mini-PC run (with the desktop, or bare) is MCP's verdict (crates/mcp/src/tools/run_ktests.rs: a Screen
//! test runs only while nothing holds the screen) and host/tests/minipc/README.md (Picture and WithGeorg only in a
//! round by hand with their CONFIG line).
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FixedRun {
    /// `cargo xtask test`: part A on the host, part B with QEMU.
    Gate,
    /// `cargo xtask fullrun` on main after each merge.
    Fullrun,
    /// host/tests/minipc/desktop.sh: every test over MCP, the desktop running.
    MinipcDesktop,
    /// host/tests/minipc/bare.sh: the desktop stopped.
    MinipcBare,
    /// A Mini-PC round by hand with `ktest_picture=on` or `ktest_georg=on` (minipc README), and the desk's other
    /// scripts there.
    MinipcHand,
    /// The Gaming-PC's remote round (host/tests/gamingpc/ran.txt).
    Gamingpc,
}

impl FixedRun {
    pub const ALL: [FixedRun; 6] = [FixedRun::Gate, FixedRun::Fullrun, FixedRun::MinipcDesktop, FixedRun::MinipcBare, FixedRun::MinipcHand, FixedRun::Gamingpc];

    pub fn word(self) -> &'static str {
        match self {
            FixedRun::Gate => "gate",
            FixedRun::Fullrun => "fullrun",
            FixedRun::MinipcDesktop => "minipc-desktop",
            FixedRun::MinipcBare => "minipc-bare",
            FixedRun::MinipcHand => "minipc-hand",
            FixedRun::Gamingpc => "gamingpc",
        }
    }

    pub fn from_word(w: &str) -> Option<FixedRun> {
        FixedRun::ALL.into_iter().find(|r| r.word() == w)
    }
}

impl fmt::Display for FixedRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.word())
    }
}

/// A class as the ktest's source writes it: `Safe`, `Run("nv/10-nvme")`, `RunHw("a/b")`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassRuns {
    pub runs: Vec<FixedRun>,
    /// The boot a `Run`/`RunHw` names: a scenario `<folder>/<script>` or one of the gate's own (`gate/...`).
    pub named: Option<String>,
}

/// The fixed runs of a class; an unknown class is an error with its text.
pub fn class_runs(class: &str) -> Result<ClassRuns, String> {
    use FixedRun::*;
    let named = |p: &str| class.strip_prefix(p).and_then(|r| r.strip_suffix("\")")).map(String::from);
    if let Some(r) = named("Run(\"") {
        return Ok(ClassRuns { runs: vec![Gate], named: Some(r) });
    }
    if let Some(r) = named("RunHw(\"") {
        return Ok(ClassRuns { runs: vec![Gate, MinipcDesktop, MinipcBare], named: Some(r) });
    }
    let runs = match class {
        "Safe" | "Display" => vec![Gate, MinipcDesktop, MinipcBare],
        "Audible" | "QemuOnly" | "Wlan" | "QemuAll" => vec![Gate],
        "Screen" => vec![Gate, MinipcBare],
        "Program" | "Hardware" => vec![MinipcDesktop, MinipcBare],
        "GamingPc" => vec![Gamingpc],
        "Picture" | "WithGeorg" => vec![MinipcHand],
        other => return Err(format!("class {other} is none of crates/ktest's classes")),
    };
    Ok(ClassRuns { runs, named: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every class of the kernel through its rule and this table: a new class fails here until the table has it (the
    /// ledger's reading of the same classes against this table: ledger.rs).
    #[test]
    fn the_table_holds_every_class_as_the_kernel_and_the_ledger_run_it() {
        for &c in ::ktest::Class::ALL {
            let text = format!("{c:?}");
            let cr = class_runs(&text).unwrap_or_else(|e| panic!("{e}"));
            let r = |x: FixedRun| cr.runs.contains(&x);
            let gate = c.runs_here(true, false, "x/y") || c.runs_here(true, true, "x/y");
            assert_eq!(r(FixedRun::Gate), gate, "{text}: gate");
            let minipc = c.on_machine(false) && (c.runs_here(false, false, "") || c.runs_here(false, true, ""));
            assert_eq!(r(FixedRun::MinipcDesktop) || r(FixedRun::MinipcBare) || r(FixedRun::MinipcHand), minipc, "{text}: Mini-PC");
            assert_eq!(r(FixedRun::Gamingpc), c.on_machine(true) && !c.on_machine(false), "{text}: Gaming-PC");
            assert!(!r(FixedRun::Fullrun), "{text}: no ktest class runs only in fullrun");
        }
        assert!(class_runs("Sometimes").is_err());
        for w in FixedRun::ALL {
            assert_eq!(FixedRun::from_word(w.word()), Some(w));
        }
    }
}

//! One identity per test, in the form `host/tests/stable.txt` already uses: `host:<crate>::<target source>::<test
//! path>`, `ktest:<name>`, `scenario:<folder>/<script>`, `step:<gate step>`. A doc test's target source is
//! `doc:<file>` and its path what libtest calls it after the file (`(line 5)`, `Type::f (line 9)`); cargo prints the
//! library's name for doc tests (`bitsos_install`), so that is their crate.
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TestId {
    Host { krate: String, target: String, path: String },
    Ktest(String),
    Scenario { folder: String, script: String },
    Step(String),
}

/// The four kinds, as the register and the records name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Host,
    Ktest,
    Scenario,
    Step,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Host, Kind::Ktest, Kind::Scenario, Kind::Step];

    pub fn word(self) -> &'static str {
        match self {
            Kind::Host => "host",
            Kind::Ktest => "ktest",
            Kind::Scenario => "scenario",
            Kind::Step => "step",
        }
    }
}

/// A test's name as its listing gives it: libtest's run line adds the test's mode after it (` - should panic`,
/// ` - compile fail`, ` - compile`: library/test/src/types.rs `TestDesc::test_mode`), which `--list` leaves away.
pub fn without_mode(name: &str) -> &str {
    [" - should panic", " - compile fail", " - compile"].iter().find_map(|m| name.strip_suffix(m)).unwrap_or(name)
}

impl TestId {
    pub fn kind(&self) -> Kind {
        match self {
            TestId::Host { .. } => Kind::Host,
            TestId::Ktest(_) => Kind::Ktest,
            TestId::Scenario { .. } => Kind::Scenario,
            TestId::Step(_) => Kind::Step,
        }
    }

    /// A doc test of `krate` from libtest's name for it (`src/lib.rs - f (line 3)`; its mode after it, as
    /// [`without_mode`] leaves it away).
    pub fn doc_test(krate: &str, name: &str) -> Option<TestId> {
        let name = without_mode(name);
        let (file, item) = name.split_once(" - ")?;
        (file.contains('/') && !item.is_empty())
            .then(|| TestId::Host { krate: krate.to_string(), target: format!("doc:{file}"), path: item.to_string() })
    }

    pub fn parse(s: &str) -> Result<TestId, String> {
        let bad = |why: &str| Err(format!("test identity {s:?}: {why}"));
        let Some((kind, name)) = s.split_once(':') else { return bad("no kind prefix (host:, ktest:, scenario:, step:)") };
        match kind {
            "host" => {
                let Some((krate, target, path)) = crate::stable::host_key_parts(name) else {
                    return bad("want host:<crate>::<target source>::<test path>");
                };
                if krate.contains([' ', '/']) || target.contains(' ') && !target.starts_with("doc:") {
                    return bad("a crate or target with a space or a slash in the wrong place");
                }
                Ok(TestId::Host { krate: krate.into(), target: target.into(), path: path.into() })
            }
            "ktest" if crate::stable::is_ktest_name(name) => Ok(TestId::Ktest(name.into())),
            "ktest" => bad("a ktest name is dotted lower-case words"),
            "scenario" => match name.split_once('/') {
                Some((f, sc)) if !f.is_empty() && !sc.is_empty() && !sc.contains(['/', ' ']) && !f.contains(' ') => {
                    Ok(TestId::Scenario { folder: f.into(), script: sc.into() })
                }
                _ => bad("want scenario:<folder>/<script>"),
            },
            "step" if !name.trim().is_empty() && name.trim() == name => Ok(TestId::Step(name.into())),
            "step" => bad("an empty step name or one with spaces around it"),
            _ => bad("unknown kind"),
        }
    }
}

impl fmt::Display for TestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TestId::Host { krate, target, path } => write!(f, "host:{krate}::{target}::{path}"),
            TestId::Ktest(n) => write!(f, "ktest:{n}"),
            TestId::Scenario { folder, script } => write!(f, "scenario:{folder}/{script}"),
            TestId::Step(n) => write!(f, "step:{n}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each of the four kinds prints exactly as it parses.
    #[test]
    fn every_kind_prints_as_it_parses() {
        for s in [
            "host:hidparse::tests/fuzz.rs::large_hostile_shapes_stay_linear",
            "host:bitsos-install::src/main.rs::tests::b",
            "host:mcpreg::doc:lib/mcpreg/src/lib.rs::(line 5)",
            "host:acpi::doc:src/lib.rs::cst::Cst::read (line 12)",
            "ktest:mm.alloc.big",
            "scenario:rb/20-reload",
            "step:host tests",
            "step:ktest paging smp8",
        ] {
            let id = TestId::parse(s).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(id.to_string(), s);
        }
        assert_eq!(TestId::parse("ktest:a.b").unwrap().kind(), Kind::Ktest);
    }

    /// An identity of no kind or the wrong shape is refused.
    #[test]
    fn malformed_identities_are_refused() {
        for s in ["mm.alloc", "kest:mm.alloc", "ktest:Mm.Alloc", "host:hidparse::a", "host:a b::src/x.rs::t", "scenario:reload",
            "scenario:a/b/c", "scenario:a/b c", "step:", "step: x", "host::src/lib.rs::t", "host:a::src/lib.rs::"]
        {
            assert!(TestId::parse(s).is_err(), "{s}");
        }
    }

    /// A doc test's run line and its listing give one identity.
    #[test]
    fn doc_tests_lose_the_compile_word_of_their_run_line() {
        let run = TestId::doc_test("bitsact", "lib/bitsact/src/lib.rs - (line 8) - compile").unwrap();
        let listed = TestId::doc_test("bitsact", "lib/bitsact/src/lib.rs - (line 8)").unwrap();
        assert_eq!(run, listed);
        assert_eq!(run.to_string(), "host:bitsact::doc:lib/bitsact/src/lib.rs::(line 8)");
        assert_eq!(TestId::doc_test("a", "src/lib.rs - X::f (line 3) - compile fail").unwrap().to_string(), "host:a::doc:src/lib.rs::X::f (line 3)");
        assert!(TestId::doc_test("a", "no dash here").is_none());
    }

    /// Every line of the list the interim run reads is an identity of the register's form.
    #[test]
    fn every_line_of_stable_txt_parses() {
        let root = crate::util::root();
        let text = std::fs::read_to_string(root.join(crate::stable::FILE)).unwrap();
        let mut n = 0;
        for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let id = TestId::parse(l).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(id.to_string(), l);
            n += 1;
        }
        assert!(n > 1000, "{n} lines");
    }
}

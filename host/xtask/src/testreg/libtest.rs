//! The one reader of cargo's and libtest's output: which binary runs (`Running ...`, `Doc-tests ...`), each test's
//! line (`test x ... ok`, `FAILED`, `ignored`, with `--report-time`'s `<0.012s>`), a failed test's captured output
//! (`---- x stdout ----` up to the `failures:` list), a binary's `finished in`. The gate's record hook and
//! `stable-list`'s log scanner both read through it.
use super::id::TestId;
use super::record::Outcome;

/// One line of a test run, as far as it matters here.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// (crate if the path names it, target source).
    Running(Option<String>, String),
    /// `Doc-tests <library>`.
    DocTests(String),
    Test { name: String, outcome: Outcome, secs: Option<f64> },
    /// `test result: ... finished in 0.19s`.
    Finished(Option<f64>),
    /// `---- x stdout ----`: a failed test's captured output follows.
    Captured(String),
    /// `failures:`, before the captured blocks and before the list of the failed names after them.
    Failures,
    Other,
}

fn secs_of(s: &str) -> Option<f64> {
    s.trim().strip_prefix('<')?.strip_suffix('>')?.strip_suffix('s')?.parse().ok()
}

pub fn parse_line(l: &str) -> Line {
    let l = l.trim_end_matches(['\r', '\n']);
    if let Some((krate, _, target)) = crate::stable::running_binary(l) {
        return Line::Running(krate, target);
    }
    if let Some(lib) = l.trim_start().strip_prefix("Doc-tests ") {
        return Line::DocTests(lib.trim().to_string());
    }
    if let Some(name) = l.strip_prefix("---- ").and_then(|r| r.strip_suffix(" stdout ----").or_else(|| r.strip_suffix(" stderr ----"))) {
        return Line::Captured(name.to_string());
    }
    if l == "failures:" {
        return Line::Failures;
    }
    if let Some(r) = l.strip_prefix(RESULT) {
        let secs = r.rsplit_once("finished in ").and_then(|(_, s)| s.trim().strip_suffix('s')?.parse().ok());
        return Line::Finished(secs);
    }
    let Some((name, res)) = l.strip_prefix("test ").and_then(|r| r.split_once(" ... ")) else { return Line::Other };
    let (word, rest) = res.split_once([' ', ',']).unwrap_or((res, ""));
    let outcome = match word {
        "ok" => Outcome::Pass,
        "FAILED" => Outcome::Fail,
        "ignored" => Outcome::Ignored,
        _ => return Line::Other,
    };
    // `ok <0.003s>`; an ignored test's reason follows a comma.
    let secs = secs_of(rest);
    if !rest.trim().is_empty() && secs.is_none() && outcome != Outcome::Ignored {
        return Line::Other;
    }
    Line::Test { name: name.to_string(), outcome, secs }
}

const RESULT: &str = "test result: ";

/// A `test result: ok. 92 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.19s` line's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub passed: usize,
    pub failed: usize,
    pub ignored: usize,
    pub measured: usize,
}

impl Counts {
    pub fn ran(&self) -> usize {
        self.passed + self.failed + self.ignored + self.measured
    }

    pub fn add(&mut self, o: &Counts) {
        self.passed += o.passed;
        self.failed += o.failed;
        self.ignored += o.ignored;
        self.measured += o.measured;
    }
}

/// The counts of a `test result:` line; `None` for any other line or one without all four counts.
pub fn result_counts(l: &str) -> Option<Counts> {
    let r = l.trim_end_matches(['\r', '\n']).strip_prefix(RESULT)?;
    let mut c = Counts::default();
    let mut seen = 0;
    for part in r.split(['.', ';']) {
        let mut w = part.split_whitespace();
        let (Some(n), Some(word)) = (w.next(), w.next()) else { continue };
        let Ok(n) = n.parse() else { continue };
        let slot = match word {
            "passed" => &mut c.passed,
            "failed" => &mut c.failed,
            "ignored" => &mut c.ignored,
            "measured" => &mut c.measured,
            _ => continue,
        };
        *slot = n;
        seen += 1;
    }
    (seen == 4).then_some(c)
}

/// The binary whose test lines follow.
#[derive(Clone, Debug, PartialEq)]
enum Bin {
    Unit(Option<String>, String),
    Doc(String),
}

/// A test line read with the binary it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub enum Seen {
    /// Its identity; `Err((target source if known, path))` when no line named its crate.
    Test { id: Result<TestId, (Option<String>, String)>, outcome: Outcome, secs: Option<f64> },
    /// The end of a binary's run with its seconds.
    Finished(Option<f64>),
    /// A new binary starts.
    Binary,
    /// The captured output of this test follows (its identity as for `Test`).
    Captured(Result<TestId, (Option<String>, String)>),
    /// A `failures:` line: a captured block ends there.
    Failures,
}

/// Reads lines in order and names each test. `one_crate`: the crate of a step that tests one package, for the old
/// layout (`.../deps/<bin>-<hash>`) whose path names no crate.
#[derive(Default)]
pub struct Tracker {
    bin: Option<Bin>,
    one_crate: Option<String>,
}

impl Tracker {
    pub fn new(one_crate: Option<&str>) -> Tracker {
        Tracker { bin: None, one_crate: one_crate.map(String::from) }
    }

    pub fn line(&mut self, l: &str) -> Option<Seen> {
        match parse_line(l) {
            Line::Running(k, t) => {
                self.bin = Some(Bin::Unit(k.or_else(|| self.one_crate.clone()), t));
                Some(Seen::Binary)
            }
            Line::DocTests(lib) => {
                self.bin = Some(Bin::Doc(lib));
                Some(Seen::Binary)
            }
            Line::Finished(s) => Some(Seen::Finished(s)),
            Line::Test { name, outcome, secs } => Some(Seen::Test { id: self.id_of(&name), outcome, secs }),
            Line::Captured(name) => Some(Seen::Captured(self.id_of(&name))),
            Line::Failures => Some(Seen::Failures),
            Line::Other => None,
        }
    }

    pub fn id_of(&self, name: &str) -> Result<TestId, (Option<String>, String)> {
        let path = super::id::without_mode(name);
        match &self.bin {
            Some(Bin::Unit(Some(k), t)) if !path.contains(' ') => Ok(TestId::Host { krate: k.clone(), target: t.clone(), path: path.to_string() }),
            Some(Bin::Doc(lib)) => TestId::doc_test(lib, name).ok_or((None, name.to_string())),
            Some(Bin::Unit(_, t)) => Err((Some(t.clone()), name.to_string())),
            None => Err((None, name.to_string())),
        }
    }
}

/// What a failed test's captured lines say: the panic's message first, then where it panicked (`thread 'x' panicked
/// at <file:line:col>:`, the message on the lines after it, up to the backtrace note); a block with no panic line is
/// its last lines.
pub fn failure_text(block: &[String]) -> String {
    let lines: Vec<&str> = block.iter().map(|l| l.trim_end()).filter(|l| !l.is_empty()).collect();
    let at = lines.iter().rposition(|l| l.starts_with("thread '") && l.contains("' panicked at "));
    match at {
        Some(i) => {
            let place = lines[i].rsplit_once("' panicked at ").map_or("", |(_, p)| p.trim_end_matches(':'));
            let msg: Vec<&str> = lines[i + 1..].iter().copied().take_while(|l| !l.starts_with("note: run with `RUST_BACKTRACE") && !l.starts_with("stack backtrace:")).collect();
            format!("{} (panicked at {place})", msg.join("\n"))
        }
        None => lines[lines.len().saturating_sub(10)..].join("\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every kind of libtest line is read, `--report-time`'s seconds included.
    #[test]
    fn every_kind_of_test_line_is_read() {
        let t = |name: &str, o, s| Line::Test { name: name.into(), outcome: o, secs: s };
        assert_eq!(parse_line("test a::b ... ok"), t("a::b", Outcome::Pass, None));
        assert_eq!(parse_line("test a::b ... ok <0.012s>"), t("a::b", Outcome::Pass, Some(0.012)));
        assert_eq!(parse_line("test a::b ... FAILED <1.500s>\r"), t("a::b", Outcome::Fail, Some(1.5)));
        assert_eq!(parse_line("test tests::sweep ... ignored"), t("tests::sweep", Outcome::Ignored, None));
        assert_eq!(parse_line("test x ... ignored, needs the pool image"), t("x", Outcome::Ignored, None));
        assert_eq!(parse_line("test src/lib.rs - f (line 3) ... ok"), t("src/lib.rs - f (line 3)", Outcome::Pass, None));
        assert_eq!(parse_line("test x ... okay then"), Line::Other);
        assert_eq!(parse_line("test x has started running for over 60 seconds"), Line::Other);
        assert_eq!(parse_line("test result: ok. 92 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.19s"), Line::Finished(Some(0.19)));
        assert_eq!(parse_line("   Doc-tests amdgpu_fmt"), Line::DocTests("amdgpu_fmt".into()));
        assert_eq!(parse_line("---- tests::b stdout ----"), Line::Captured("tests::b".into()));
        assert_eq!(parse_line("---- src/lib.rs - f (line 3) stdout ----\n"), Line::Captured("src/lib.rs - f (line 3)".into()));
        assert_eq!(parse_line("failures:"), Line::Failures);
        assert_eq!(parse_line("    failures: 3"), Line::Other);
    }

    /// A failed test's text is its panic's message and place; without a panic line, its last lines.
    #[test]
    fn a_failure_text_is_the_panic_message_first() {
        let b = |s: &str| s.lines().map(String::from).collect::<Vec<_>>();
        let block = b("some output\n\nthread 'tests::b' panicked at tests/local.rs:230:5:\nassertion `left == right` failed\n  left: 1\n right: 2\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n");
        assert_eq!(failure_text(&block), "assertion `left == right` failed\n  left: 1\n right: 2 (panicked at tests/local.rs:230:5)");
        assert_eq!(failure_text(&b("Error: \"no socket\"\n")), "Error: \"no socket\"");
        assert_eq!(failure_text(&[]), "");
    }

    /// A gate log's order: cargo's `Running` line, then its binary's lines; the old layout takes the step's crate; a #[should_panic] test is named without its ` - should panic`, as its listing names it
    #[test]
    fn the_tracker_names_each_test_by_its_binary() {
        let mut tr = Tracker::new(Some("atspid"));
        assert_eq!(tr.line("test early ... ok"), Some(Seen::Test { id: Err((None, "early".into())), outcome: Outcome::Pass, secs: None }));
        assert_eq!(tr.line("     Running unittests src/lib.rs (target/debug/build/hidparse/1/out/hidparse-1)"), Some(Seen::Binary));
        let Some(Seen::Test { id: Ok(id), .. }) = tr.line("test tests::x ... ok <0.001s>") else { panic!() };
        assert_eq!(id.to_string(), "host:hidparse::src/lib.rs::tests::x");
        let Some(Seen::Test { id: Ok(id), .. }) = tr.line("test tests::y - should panic ... ok <0.003s>") else { panic!("a should-panic test has no identity") };
        assert_eq!(id.to_string(), "host:hidparse::src/lib.rs::tests::y");
        tr.line("     Running tests/bridge.rs (/x/target/atspid-test/debug/deps/bridge-d3818edd56b0a9d0)");
        let Some(Seen::Test { id: Ok(id), .. }) = tr.line("test end_to_end ... FAILED") else { panic!() };
        assert_eq!(id.to_string(), "host:atspid::tests/bridge.rs::end_to_end");
        tr.line("   Doc-tests bitsact");
        let Some(Seen::Test { id: Ok(id), .. }) = tr.line("test lib/bitsact/src/lib.rs - (line 8) - compile ... ok") else { panic!() };
        assert_eq!(id.to_string(), "host:bitsact::doc:lib/bitsact/src/lib.rs::(line 8)");
        let mut plain = Tracker::new(None);
        plain.line("     Running unittests src/lib.rs (/v/target/debug/deps/bitsmusik-44426455d4112e30)");
        assert_eq!(plain.id_of("t"), Err((Some("src/lib.rs".into()), "t".into())));
    }
}

//! One test process (a test binary, or `cargo test --doc`) with its output caught whole and read for the records:
//! one line per test, its seconds from libtest's `--report-time` where the step's toolchain is the nightly, else its
//! binary's `finished in` (marked so). The gate runs many of them side by side (suite/hostbins.rs) and writes each
//! one's output as one block, so the readers of the log see a binary's lines right after its `Running` line.
use super::id::TestId;
use super::libtest::{Seen, Tracker};
use super::record::{Outcome, Run, SecsOf, TestRec};
use crate::suite::host_steps::HostStep;
use crate::util::*;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

/// libtest's options for per-test seconds (nightly only; they only report, they judge nothing).
pub const REPORT_TIME: [&str; 2] = ["-Zunstable-options", "--report-time"];

/// Runs `c` with stdout and stderr through one pipe (so a line keeps its place), puts every line into `out`, gives
/// each line to `rec`, and returns the exit status: the caller judges it.
///
/// The end is the process's exit, never the pipe's end: a helper a test started and left behind (a settingsd, a
/// stand-in socket) keeps the pipe's write end open after the process is gone. So once it has ended, this writes an
/// end mark into the pipe itself; the pipe keeps order, so every line the process wrote has been read when the mark is.
pub fn run_piped(c: &mut Command, what: &str, rec: &mut Recorder, out: &mut Vec<u8>) -> Result<ExitStatus, String> {
    let (reader, writer) = std::io::pipe().map_err(|e| format!("{what}: cannot make a pipe: {e}"))?;
    let w2 = writer.try_clone().map_err(|e| format!("{what}: cannot share the pipe: {e}"))?;
    let mut ours = Some(writer.try_clone().map_err(|e| format!("{what}: cannot share the pipe: {e}"))?);
    let mut child = c.stdout(writer).stderr(w2).spawn().map_err(|e| format!("{what}: cannot start: {e}"))?;
    // The command keeps its copies of the pipe's write end until they are replaced.
    c.stdout(Stdio::null()).stderr(Stdio::null());
    let lines = read_lines(reader);
    let mark = end_mark();
    let mut status = None;
    loop {
        if status.is_none() {
            match child.try_wait() {
                Ok(Some(st)) => {
                    status = Some(st);
                    let w = ours.take().expect("written once").write_all(mark.as_bytes());
                    w.map_err(|e| format!("{what}: cannot mark the end of its output: {e}"))?;
                }
                Ok(None) => {}
                Err(e) => {
                    stop_child(&mut child, what);
                    return Err(format!("{what}: cannot wait: {e}"));
                }
            }
        }
        let buf = match lines.recv_timeout(POLL) {
            Ok(Ok(buf)) => buf,
            Ok(Err(e)) => {
                if status.is_none() {
                    stop_child(&mut child, what);
                }
                return Err(format!("{what}: reading its output: {e}"));
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(format!("{what}: the reader of its output ended before its last line")),
        };
        let (line, end) = match buf.strip_suffix(mark.as_bytes()) {
            Some(head) => (head, true),
            None => (&buf[..], false),
        };
        if !line.is_empty() {
            out.extend_from_slice(line);
            rec.line(&String::from_utf8_lossy(line));
        }
        if end {
            break;
        }
    }
    rec.flush();
    Ok(status.expect("the end mark follows the end"))
}

/// libtest's exit status when tests of its binary failed.
pub const LIBTEST_FAILED: i32 = 101;

/// A binary's red when only tests of it failed (libtest's failure status, every listed test ran): each failed test has
/// its record.
pub fn binary_tests_failed() -> String {
    format!("failed (exit status: {LIBTEST_FAILED})")
}

/// The step's red when only tests failed: `xtask reds` reads the step as a collector of their records. Any other red
/// of a binary (a signal, another status, a lost result line, a count that differs from its listing) is named in the
/// step's red instead, and the step is its own red.
pub fn tests_failed(what: &str) -> String {
    format!("{what}: {}", binary_tests_failed())
}

/// How often the wait for cargo's end looks again while its output is quiet.
const POLL: Duration = Duration::from_millis(50);

/// A line no test writes: this process, the clock's nanoseconds.
fn end_mark() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("the host's clock is past 1970");
    format!("\u{1}xtask: end of the step's output {} {}\n", std::process::id(), t.as_nanos())
}

/// The pipe's lines on a thread of their own (it ends with the pipe, after a helper left behind ends too).
fn read_lines(reader: std::io::PipeReader) -> Receiver<Result<Vec<u8>, std::io::Error>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut r = BufReader::new(reader);
        loop {
            let mut buf = Vec::new();
            let got = r.read_until(b'\n', &mut buf);
            let end = !matches!(got, Ok(n) if n > 0);
            let sent = match got {
                Ok(0) => Ok(()),
                Ok(_) => tx.send(Ok(buf)),
                Err(e) => tx.send(Err(e)),
            };
            if end || sent.is_err() {
                break;
            }
        }
    });
    rx
}

/// Turns a step's lines into records; a binary's records wait for its `finished in` when they carry no seconds, and
/// a failed test's for its captured output (libtest prints it after every test line of the binary).
pub struct Recorder<'a> {
    tracker: Tracker,
    step: &'static str,
    run: Option<&'a Run>,
    pending: Vec<TestRec>,
    /// The failed test whose captured lines are being read, and the lines so far.
    captured: Option<(TestId, Vec<String>)>,
}

impl<'a> Recorder<'a> {
    pub fn new(step: &HostStep, run: Option<&'a Run>) -> Recorder<'a> {
        Recorder { tracker: Tracker::new(step.one_crate), step: step.name, run, pending: Vec::new(), captured: None }
    }

    /// The captured block read so far becomes its test's message.
    fn end_captured(&mut self) {
        if let Some((id, lines)) = self.captured.take() {
            let text = super::libtest::failure_text(&lines);
            match self.pending.iter_mut().find(|r| r.id == id && r.outcome == Outcome::Fail) {
                Some(r) => r.message = Some(text),
                None => warn("results", &format!("{}: the captured output of {id} follows no failed test line of its binary", self.step)),
            }
        }
    }

    pub fn line(&mut self, l: &str) {
        if self.run.is_none() {
            return;
        }
        let seen = self.tracker.line(l);
        if seen.is_some() {
            self.end_captured();
        } else if let Some((_, lines)) = &mut self.captured {
            lines.push(l.trim_end_matches(['\r', '\n']).to_string());
            return;
        }
        match seen {
            Some(Seen::Test { id, outcome, secs }) => {
                let id = match id {
                    Ok(id) => id,
                    Err((t, p)) => {
                        warn("results", &format!("{}: test {p} of {} has no crate, not recorded", self.step, t.as_deref().unwrap_or("no binary")));
                        return;
                    }
                };
                let mut r = TestRec::new(id, outcome);
                r.secs = secs.filter(|_| outcome != Outcome::Ignored);
                r.step = Some(self.step.to_string());
                self.pending.push(r);
            }
            Some(Seen::Finished(secs)) => {
                for r in self.pending.iter_mut().filter(|r| r.secs.is_none() && r.outcome != Outcome::Ignored) {
                    r.secs = secs;
                    r.secs_of = SecsOf::Binary;
                }
                self.flush();
            }
            Some(Seen::Binary) => self.flush(),
            Some(Seen::Captured(Ok(id))) => self.captured = Some((id, Vec::new())),
            Some(Seen::Captured(Err((_, p)))) => warn("results", &format!("{}: the captured output of {p} names no test of a known crate", self.step)),
            Some(Seen::Failures) | None => {}
        }
    }

    /// Writes what is held (a binary that died before its `test result` line keeps its tests' lines).
    pub fn flush(&mut self) {
        self.end_captured();
        if let Some(run) = self.run {
            for r in self.pending.drain(..) {
                run.test(&r);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi_diff::Json;
    use crate::suite::host_steps::HOST_STEPS;

    /// A step's lines as cargo writes them (the `Running` line on stderr): each test recorded once, a test without its
    /// own seconds with its binary's, and the exit status given back as it was.
    #[test]
    fn a_steps_output_becomes_one_record_per_test() {
        let root = std::env::temp_dir().join(format!("xt-hostrun-{}", std::process::id()));
        crate::util::unstick(&root);
        std::fs::create_dir_all(&root).unwrap();
        let run = Run::open(&root, crate::testreg::record::RunKind::Gate).unwrap();
        let script = "echo '     Running tests/bridge.rs (/t/target/atspid-test/debug/deps/bridge-1)' >&2\n\
            echo 'test a ... ok <0.500s>'\necho 'test b ... FAILED'\necho 'test c ... ignored'\n\
            echo 'test result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 2.00s'\nexit 101\n";
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        // The atspid step runs the stable toolchain: no libtest options are added to the command.
        let mut echo = Vec::new();
        let st = run_piped(&mut c, "a fake binary", &mut Recorder::new(&HOST_STEPS[2], Some(&run)), &mut echo).unwrap();
        assert!(String::from_utf8_lossy(&echo).starts_with("     Running tests/bridge.rs"), "every line is kept, in order");
        assert_eq!(st.code(), Some(101));
        let lines = crate::testreg::record::read_file(run.path()).unwrap();
        let got: Vec<(String, String, Option<f64>, Option<String>)> = lines
            .iter()
            .filter(|j| j.get("type").and_then(Json::as_str) == Some("test"))
            .map(|j| {
                let s = |k: &str| j.get(k).and_then(Json::as_str).map(String::from);
                let secs = match j.get("secs") {
                    Some(Json::Num(n)) => Some(*n),
                    _ => None,
                };
                (s("id").unwrap(), s("result").unwrap(), secs, s("secs_of"))
            })
            .collect();
        let row = |id: &str, r: &str, s: Option<f64>, of: Option<&str>| (id.to_string(), r.to_string(), s, of.map(String::from));
        assert_eq!(got, [
            row("host:atspid::tests/bridge.rs::a", "pass", Some(0.5), Some("test")),
            row("host:atspid::tests/bridge.rs::b", "fail", Some(2.0), Some("binary")),
            row("host:atspid::tests/bridge.rs::c", "ignored", None, None),
        ]);
        assert!(!HOST_STEPS[2].nightly(&root) && HOST_STEPS[0].nightly(&root));
        crate::util::unstick(&root);
    }

    fn scratch(what: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("xt-hostrun-{what}-{}", std::process::id()));
        crate::util::unstick(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn test_lines(run: &Run) -> Vec<(String, Option<f64>, Option<String>)> {
        let lines = crate::testreg::record::read_file(run.path()).unwrap();
        lines
            .iter()
            .filter(|j| j.get("type").and_then(Json::as_str) == Some("test"))
            .map(|j| {
                let secs = match j.get("secs") {
                    Some(Json::Num(n)) => Some(*n),
                    _ => None,
                };
                (j.get("id").and_then(Json::as_str).unwrap().to_string(), secs, j.get("secs_of").and_then(Json::as_str).map(String::from))
            })
            .collect()
    }

    /// A helper a test left behind, which holds the pipe, does not hold the run: it ends on the process's status.
    /// Every line cargo wrote is read, and the end mark is in no echo.
    #[test]
    fn a_helper_left_behind_does_not_hold_the_step() {
        let root = scratch("helper");
        let run = Run::open(&root, crate::testreg::record::RunKind::Gate).unwrap();
        let pid_file = root.join("helper.pid");
        let script = format!(
            "echo '     Running tests/bridge.rs (/t/target/atspid-test/debug/deps/bridge-1)' >&2\n\
             sleep 600 &\necho $! > {}\necho 'test a ... ok'\n",
            pid_file.display()
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let run2 = run.clone();
        std::thread::spawn(move || {
            let mut c = Command::new("sh");
            c.args(["-c", &script]);
            let mut echo = Vec::new();
            let r = run_piped(&mut c, "a fake binary", &mut Recorder::new(&HOST_STEPS[2], Some(&run2)), &mut echo).map(|st| st.success());
            tx.send((r, echo)).unwrap();
        });
        let got = rx.recv_timeout(Duration::from_secs(120));
        // The helper is this test's own child's child: stopped by its PID.
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        assert!(Command::new("kill").arg(pid.trim()).status().unwrap().success());
        let (r, echo) = got.expect("the step ended while the helper held its output");
        assert_eq!(r, Ok(true));
        assert!(String::from_utf8_lossy(&echo).ends_with("test a ... ok\n"), "no end mark in the echo");
        assert_eq!(test_lines(&run), [("host:atspid::tests/bridge.rs::a".to_string(), None, None)]);
        crate::util::unstick(&root);
    }

    /// A binary that died before its `test result` line keeps its tests' records, without seconds.
    /// The next binary's `Running` line writes them.
    #[test]
    fn a_binary_that_died_keeps_its_records() {
        let root = scratch("died");
        let run = Run::open(&root, crate::testreg::record::RunKind::Gate).unwrap();
        let mut rec = Recorder::new(&HOST_STEPS[2], Some(&run));
        rec.line("     Running tests/bridge.rs (/t/target/atspid-test/debug/deps/bridge-1)\n");
        rec.line("test a ... ok\n");
        rec.line("test b ... ok\n");
        rec.line("     Running tests/other.rs (/t/target/atspid-test/debug/deps/other-1)\n");
        let id = |t: &str| format!("host:atspid::tests/bridge.rs::{t}");
        assert_eq!(test_lines(&run), [(id("a"), None, None), (id("b"), None, None)], "written at the next binary, not at the end");
        crate::util::unstick(&root);
    }

    /// A failed test's record carries its panic's message from the captured block; a passed one carries none.
    #[test]
    fn a_failed_test_carries_its_captured_message() {
        let root = scratch("message");
        let run = Run::open(&root, crate::testreg::record::RunKind::Gate).unwrap();
        let mut rec = Recorder::new(&HOST_STEPS[2], Some(&run));
        for l in [
            "     Running tests/bridge.rs (/t/target/atspid-test/debug/deps/bridge-1)",
            "test a ... ok",
            "test b ... FAILED",
            "",
            "failures:",
            "",
            "---- b stdout ----",
            "thread 'b' panicked at tests/bridge.rs:9:5:",
            "the \"bus\" did not answer",
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
            "",
            "",
            "failures:",
            "    b",
            "",
            "test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.50s",
        ] {
            rec.line(&format!("{l}\n"));
        }
        let lines = crate::testreg::record::read_file(run.path()).unwrap();
        let msg: Vec<Option<&str>> = lines.iter().filter(|j| j.get("type").and_then(Json::as_str) == Some("test")).map(|j| j.get("message").and_then(Json::as_str)).collect();
        assert_eq!(msg, [None, Some("the \"bus\" did not answer (panicked at tests/bridge.rs:9:5)")]);
        crate::util::unstick(&root);
    }
}

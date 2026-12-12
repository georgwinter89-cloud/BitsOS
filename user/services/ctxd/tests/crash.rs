//! Brief CX-1 / DESIGN §11.2: kill -9 during indexing and during a commit. After every kill the data
//! folder holds the old or the new generation, never a broken one; the final index equals a clean
//! rebuild (same top 10 for all 20 test queries).

mod common;
use common::*;
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The test set eight times over, each copy made unique, so a run takes a few seconds.
fn corpus(dir: &Path) -> usize {
    let mut n = 0;
    for copy in 0..8 {
        let sub = dir.join(format!("kopie-{copy}"));
        std::fs::create_dir_all(&sub).unwrap();
        for e in std::fs::read_dir(eval_docs()).unwrap().flatten() {
            let mut b = std::fs::read(e.path()).unwrap();
            b.extend_from_slice(format!("\nKopie {copy}\n").as_bytes());
            std::fs::write(sub.join(e.file_name()), b).unwrap();
            n += 1;
        }
    }
    n
}

fn ctxd(data: &Path, root: &Path) -> Command {
    let mut c = Command::new(bin());
    c.args(["--data", data.to_str().unwrap(), "--root", root.to_str().unwrap(), "--embedder", "fake"]);
    c.env("CTXD_TEST_EMBED_DELAY_MS", "25");
    c
}

fn verify(data: &Path, root: &Path) -> Value {
    let out = ctxd(data, root).arg("verify").output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    assert!(out.status.success() && v["ok"] == Value::Bool(true), "broken data folder after kill: {v}");
    v
}

/// Top 10 as (score, path), sorted so that exact ties between the identical copies compare equal.
fn top10(data: &Path, root: &Path, q: &str) -> Vec<(String, String)> {
    let out = ctxd(data, root).env_remove("CTXD_TEST_EMBED_DELAY_MS").args(["search", q, "--json"]).output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut r: Vec<(String, String)> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (format!("{:.3}", i["score"].as_f64().unwrap()), i["path"].as_str().unwrap().to_string()))
        .collect();
    r.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    // Equal scores at the cut may pick different copies; compare the scores there, paths above it.
    let cut = r.last().map(|x| x.0.clone()).unwrap_or_default();
    r.into_iter().map(|(s, p)| if s == cut { (s, String::new()) } else { (s, p) }).collect()
}

/// The text and vector cache files of a data folder (finished ones: a file being written has a dot name).
fn cached(data: &Path) -> usize {
    fn files(d: &Path) -> usize {
        let rd = match std::fs::read_dir(d) {
            Ok(rd) => rd,
            // Not made yet (the run has written nothing there), or a temporary folder that just went.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return 0,
            Err(e) => panic!("{}: {e}", d.display()),
        };
        let mut n = 0;
        for e in rd {
            let e = e.unwrap_or_else(|e| panic!("{}: {e}", d.display()));
            if e.file_type().unwrap_or_else(|err| panic!("{}: {err}", e.path().display())).is_dir() {
                n += files(&e.path());
            } else if !e.file_name().to_string_lossy().starts_with('.') {
                n += 1;
            }
        }
        n
    }
    files(&data.join("text")) + files(&data.join("cache"))
}

#[test]
fn kill9_during_indexing_and_commit() {
    let d = tmp("crash");
    let root = d.join("docs");
    let n = corpus(&root);
    assert!(n > 1000);

    // Reference: one clean run.
    let reference = d.join("ref");
    let t = Instant::now();
    let st = ctxd(&reference, &root).arg("index").stdout(Stdio::null()).status().unwrap();
    assert!(st.success());
    let full = cached(&reference);
    eprintln!("clean index of {n} docs: {:?}, {full} cache files", t.elapsed());

    // Crash runs: kill -9 at spread-out points of the index's work. The points are counted in the cache files it
    // wrote (its texts, then its vectors), not in time: every run after a kill takes the finished documents from
    // the caches and ends sooner than the clean run. Each point lies the fraction into the work its own run still
    // has (the clean run's files minus those cached when it starts): a run overshoots its point by what its workers
    // write between two looks, more on a loaded host, and a point counted from the clean run alone could then lie
    // behind the next run's start (W62 KR: 3 hits once in a gate). A kill counts as a hit only where the run had
    // its point still ahead when it started and was still running when its caches reached it.
    let data = d.join("crashed");
    let mut hits = 0;
    for frac in [0.05, 0.15, 0.3, 0.45, 0.6, 0.75, 0.9] {
        let start = cached(&data);
        let point = start + (full.saturating_sub(start) as f64 * frac).ceil() as usize;
        let ahead = start < point;
        let mut c = ctxd(&data, &root).arg("index").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        while c.try_wait().unwrap().is_none() && cached(&data) < point {
            std::thread::sleep(Duration::from_millis(2));
        }
        let running = c.try_wait().unwrap().is_none();
        if ahead && running {
            hits += 1;
        }
        c.kill().unwrap(); // SIGKILL
        c.wait().unwrap();
        eprintln!("kill at {frac}: {start} cached at the start, point {point}, {} cached after the kill, ahead {ahead}, running {running}", cached(&data));
        verify(&data, &root);
    }
    eprintln!("{hits} of 7 kills hit a running index");
    assert!(hits >= 4, "only {hits} kills hit a running index");

    // A kill exactly between the fsync of a new generation and the CURRENT switch.
    let before = verify(&data, &root)["generation"].clone();
    let extra = root.join("kopie-1/zusatz.txt");
    std::fs::write(&extra, "Zusatz für die Commit-Probe").unwrap();
    let mut c = ctxd(&data, &root)
        .env("CTXD_TEST_COMMIT_PAUSE_MS", "20000")
        .arg("index")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut r = BufReader::new(c.stderr.take().unwrap());
    let mut line = String::new();
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        line.clear();
        if r.read_line(&mut line).unwrap() == 0 || line.contains("commit pause") {
            break;
        }
    }
    assert!(line.contains("commit pause"), "never reached the commit window");
    c.kill().unwrap();
    c.wait().unwrap();
    let after = verify(&data, &root);
    assert_eq!(after["generation"], before, "the half-committed generation must not be live");
    std::fs::remove_file(&extra).unwrap();

    // Restart: finishes from the caches and equals the clean rebuild.
    let st = ctxd(&data, &root).arg("index").stdout(Stdio::null()).status().unwrap();
    assert!(st.success());
    let v = verify(&data, &root);
    let r = verify(&reference, &root);
    for k in ["docs", "chunks", "content_sum", "chunks_sum", "vectors_sum", "keyword_docs"] {
        assert_eq!(v[k], r[k], "{k} differs from the clean rebuild");
    }
    let topics: Value =
        serde_json::from_slice(&std::fs::read(repo().join("host/cx-eval/topics.json")).unwrap()).unwrap();
    let mut queries = 0;
    for t in topics["topics"].as_array().unwrap() {
        for k in ["query", "query_alt"] {
            let q = t[k].as_str().unwrap();
            assert_eq!(top10(&data, &root, q), top10(&reference, &root, q), "query {q:?}");
            queries += 1;
        }
    }
    assert_eq!(queries, 20);
}

/// llama-server must not outlive a killed ctxd (it runs under a small wrapper that watches ctxd's pipe).
#[test]
fn llama_child_dies_with_ctxd() {
    if skip_without_model("llama_child_dies_with_ctxd") {
        return;
    }
    let d = tmp("llama-orphan");
    let root = d.join("docs");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "Lohnsteuerbescheinigung 2025").unwrap();
    let cfg = write_config(&d, 29545, &[(&root, false)], "");
    let mut s = serve(&d, &cfg, "llama", 29545);
    let data = d.join("data");
    let mine = || -> Vec<u32> {
        std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|e| {
                let pid: u32 = e.file_name().to_str()?.parse().ok()?;
                let cmd = std::fs::read(e.path().join("cmdline")).ok()?;
                let cmd = String::from_utf8_lossy(&cmd).replace('\0', " ");
                (cmd.contains("llama-server") && cmd.contains(data.to_str()?) && !cmd.contains("/bin/sh"))
                    .then_some(pid)
            })
            .collect()
    };
    assert_eq!(mine().len(), 1, "one llama-server for this data folder");
    s.child.kill().unwrap(); // SIGKILL ctxd
    s.child.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && !mine().is_empty() {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(mine().is_empty(), "llama-server outlived ctxd");
}

#[test]
fn a_test_knob_that_is_not_a_number_ends_the_run_with_the_reason() {
    let base = tmp("knob");
    let (data, root) = (base.join("data"), base.join("root"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "Ein Satz.").unwrap();
    let out = ctxd(&data, &root).env("CTXD_TEST_EMBED_DELAY_MS", "viel").arg("index").output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "a mistyped knob must not run a test that checks something else: {err}");
    assert!(err.contains(r#"CTXD_TEST_EMBED_DELAY_MS="viel": not a number"#), "{err}");
}

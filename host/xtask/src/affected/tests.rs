//! Host tests of `xtask affected`: a made-up tree with its metadata, and the real tree once.
use super::*;
use std::path::PathBuf;

fn w(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn files(root: &Path) -> Vec<String> {
    let mut v = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() { todo.push(p) } else { v.push(p.strip_prefix(root).unwrap().to_string_lossy().to_string()) }
        }
    }
    v.sort();
    v
}

/// One package of a metadata answer: name, folder, path dependencies `(folder, kind)`, binaries.
fn pkg(root: &Path, name: &str, dir: &str, deps: &[(&str, &str)], bins: &[&str]) -> String {
    let r = root.display();
    let deps: Vec<String> = deps.iter().map(|(d, k)| format!(r#"{{"name":"x","path":"{r}/{d}","kind":{k}}}"#)).collect();
    let mut targets: Vec<String> = bins.iter().map(|b| format!(r#"{{"kind":["bin"],"name":"{b}"}}"#)).collect();
    targets.push(format!(r#"{{"kind":["lib"],"name":"{}"}}"#, name.replace('-', "_")));
    format!(r#"{{"name":"{name}","manifest_path":"{r}/{dir}/Cargo.toml","dependencies":[{}],"targets":[{}]}}"#, deps.join(","), targets.join(","))
}

fn meta(pkgs: &[String]) -> String {
    format!(r#"{{"packages":[{}],"workspace_members":[]}}"#, pkgs.join(","))
}

fn fake(tag: &str) -> (PathBuf, Map) {
    fake_with(tag, &[])
}

/// crates/a <- crates/b (normal) <- kernel (normal); crates/d dev-depends on a; crates/c registers through a name
/// the reader cannot see; crates/m through a macro of its own; user/prog is a program of the user workspace.
/// Scripts in host/tests/f1, f2, f3. `extra` files are written last (a script changed).
fn fake_with(tag: &str, extra: &[(&str, &str)]) -> (PathBuf, Map) {
    let root = std::env::temp_dir().join(format!("xt-affected-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    w(&root, "Cargo.toml", "[workspace]\n");
    w(&root, "crates/a/Cargo.toml", "");
    w(&root, "crates/a/src/lib.rs", "ktest!(\"aa.one\", Safe, one);\nktest::ktest!(\"aa.run\", Run(\"f1/s1\"), run);\n// ktest!(\"aa.comment\", Safe, x);\n");
    w(&root, "crates/b/Cargo.toml", "");
    w(&root, "crates/b/src/lib.rs", "const T: &str = include_str!(\"../../../user/data/inc.txt\");\nktest!(\"bb.x\", Safe, x);\nktest!(\"bb.gate\", Run(\"gate/nmi-nested\"), g);\n");
    w(&root, "crates/b/src/progs.rs", "fn p() { run(\"/bin/prog\"); }\nktest!(\"bb.prog\", Safe, p);\n");
    w(&root, "crates/c/Cargo.toml", "");
    w(&root, "crates/c/src/lib.rs", "const N: &str = \"cc.hidden\";\nktest!(N, Safe, f);\n");
    w(&root, "crates/d/Cargo.toml", "");
    w(&root, "crates/d/src/lib.rs", "ktest!(\"dd.y\", Safe, y);\n");
    w(&root, "crates/d/tests/t.rs", "let p = Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../plan/hw/t.bin\");\n");
    w(&root, "crates/m/Cargo.toml", "");
    w(&root, "crates/m/src/bb.rs", "macro_rules! bb_case {\n    ($f:ident, $test:literal) => { ktest!($test, Safe, $f); };\n}\nbb_case!(pipe, \"ul.bb.pipe\");\nbb_case!(jobs, \"ul.bb.jobs\");\n");
    w(&root, "kernel/Cargo.toml", "");
    w(&root, "kernel/src/main.rs", "ktest!(\"contract.k\", Safe, k);\n");
    w(&root, "host/xtask/src/image.rs", "let c = root.join(\"user/c\");\n");
    w(&root, "host/xtask/src/t.rs", "fn t() { w(\"crates/a/src/lib.rs\", r#\"ktest!(\"zz.text\", Safe, f);\"#); }\n");
    w(&root, "user/Cargo.toml", "[workspace]\n");
    w(&root, "user/Cargo.lock", "");
    w(&root, "user/prog/Cargo.toml", "");
    w(&root, "user/prog/src/main.rs", "fn main() {}\n");
    w(&root, "user/c/hello.c", "int main() {}\n");
    w(&root, "user/data/inc.txt", "x\n");
    w(&root, "user/data/thing.txt", "x\n");
    w(&root, "plan/hw/t.bin", "x");
    w(&root, "docs/a.md", "x");
    w(&root, "host/other/x.py", "x");
    w(&root, "host/tests/f1/s1.sh", "cargo xtask image --name s1 --ktest --config-extra \"ktest_run=f1/s1\"\n");
    w(&root, "host/tests/f1/s2.sh", "# filter in a variable\nTESTS=\"bb.x\"\ncargo xtask image --config-extra \"ktest=$TESTS;loglevel=info\"\n");
    w(&root, "host/tests/f1/s3.sh", ". \"$(dirname \"$0\")/lib.bash\"\nboot\n");
    w(&root, "host/tests/f1/lib.bash", "boot() { cargo xtask qemu; }\n");
    w(&root, "host/tests/f2/t1.sh", "cargo xtask image --config-extra \"ktest=aa,-aa.run\"\n");
    w(&root, "host/tests/f2/t2.sh", "(cd user && cargo build -p prog)\ncat \"$HERE/ref/x.txt\"\nrun /bin/prog\n");
    w(&root, "host/tests/f2/t3.sh", "grep -q x \"$ROOT/user/data/thing.txt\"\n");
    w(&root, "host/tests/f2/t5.sh", "# starts /bin/prog\ngrep -q \"prog: ready\" \"$LOG\"\n");
    w(&root, "host/tests/f2/t4.sh", "cargo xtask image --config-extra \"ktest=bb,-bb.x\"\n");
    w(&root, "host/tests/f2/ref/x.txt", "x");
    w(&root, "host/tests/f2/notes.md", "x");
    w(&root, "host/tests/f3/k.sh", "cargo xtask ktest dd --timeout 60\n");
    w(&root, "host/tests/f3/u.sh", "f() { cargo xtask image --config-extra \"ktest=$filter\"; }\nf \"$1\"\n");
    for (f, t) in extra {
        w(&root, f, t);
    }
    let rootm = vec![
        pkg(&root, "a", "crates/a", &[], &[]),
        pkg(&root, "b", "crates/b", &[("crates/a", "null")], &[]),
        pkg(&root, "c", "crates/c", &[], &[]),
        pkg(&root, "d", "crates/d", &[("crates/a", "\"dev\"")], &[]),
        pkg(&root, "m", "crates/m", &[], &[]),
        pkg(&root, "kernel", "kernel", &[("crates/b", "null"), ("crates/c", "null"), ("crates/m", "null"), ("crates/d", "null")], &[]),
    ];
    let userm = vec![pkg(&root, "prog", "user/prog", &[], &["prog"])];
    let m = Map::build(&root, &files(&root), &[(".", meta(&rootm)), ("user", meta(&userm))]).unwrap();
    (root, m)
}

fn run(m: &Map, changed: &[&str]) -> Vec<String> {
    affected(m, &changed.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap().iter().map(Line::to_string).collect()
}

#[track_caller]
fn has(v: &[String], want: &[&str]) {
    for x in want {
        assert!(v.iter().any(|l| l == x), "{x} missing from {v:#?}");
    }
}

#[track_caller]
fn lacks(v: &[String], not: &[&str]) {
    for x in not {
        assert!(!v.iter().any(|l| l == x), "{x} in {v:#?}");
    }
}

/// A leaf crate: itself and every dependent's host tests (a dev edge too), the ktests of every crate it is built
/// into, its Run scenario, the scripts whose filters pick its tests.
#[test]
fn a_leaf_crate_reaches_its_dependents() {
    let (root, m) = fake("leaf");
    let v = run(&m, &["crates/a/src/lib.rs"]);
    has(&v, &["host:a::", "host:b::", "host:d::", "host:kernel::", "ktest:aa.one", "ktest:aa.run", "ktest:bb.x", "ktest:contract.k", "scenario:f1/s1"]);
    has(&v, &["scenario:f2/t1", "scenario:f1/s2", "scenario:f3/u"]);
    lacks(&v, &["host:c::", "host:prog::", "ktest:aa.comment", "ktest:zz.text"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// A dev edge counts for host tests, never for ktests: d's tests link a, d's ktest does not change.
#[test]
fn a_dev_edge_reaches_host_tests_only() {
    let (root, m) = fake("dev");
    let v = run(&m, &["crates/a/src/lib.rs"]);
    has(&v, &["host:d::"]);
    lacks(&v, &["ktest:dd.y"]);
    let v = run(&m, &["crates/d/src/lib.rs"]);
    has(&v, &["host:d::", "host:kernel::", "ktest:dd.y", "ktest:contract.k", "scenario:f3/k"]);
    lacks(&v, &["host:a::"]);
    // `xtask ktest dd` is a bare area on a command line: a's ktests are not in it.
    lacks(&run(&m, &["crates/a/src/lib.rs"]), &["scenario:f3/k"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// Filters as the kernel reads them: `ktest=$TESTS` with TESTS spelled in the script, a bare area on a ktest=
/// line, `-` terms; a `ktest=$var` that spells nothing takes any affected test; `Run("gate/..")` is no scenario.
#[test]
fn filters_pick_the_scripts_of_the_affected_tests() {
    let (root, m) = fake("filters");
    let v = run(&m, &["crates/b/src/lib.rs"]);
    has(&v, &["host:b::", "host:kernel::", "ktest:bb.x", "ktest:bb.gate", "ktest:bb.prog", "scenario:f1/s2", "scenario:f3/u"]);
    lacks(&v, &["host:a::", "ktest:aa.one", "scenario:f1/s1", "scenario:f2/t1", "scenario:gate/nmi-nested"]);
    // t4 wants `bb` but not `bb.x`: bb.gate and bb.prog are still in it.
    has(&v, &["scenario:f2/t4"]);
    let _ = std::fs::remove_dir_all(&root);
    let (root, m) = fake_with("filters2", &[("host/tests/f2/t4.sh", "cargo xtask image --config-extra \"ktest=bb.x,-bb.x\"\n")]);
    lacks(&run(&m, &["crates/b/src/lib.rs"]), &["scenario:f2/t4"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// A library changes the scripts that source it; a file below a test folder the scripts that name it, else all of
/// the folder's scripts.
#[test]
fn test_folder_files_reach_their_scripts() {
    let (root, m) = fake("folder");
    assert_eq!(run(&m, &["host/tests/f1/lib.bash"]), ["scenario:f1/s3"]);
    assert_eq!(run(&m, &["host/tests/f2/ref/x.txt"]), ["scenario:f2/t2"]);
    assert_eq!(run(&m, &["host/tests/f2/notes.md"]), ["scenario:f2/t1", "scenario:f2/t2", "scenario:f2/t3", "scenario:f2/t4", "scenario:f2/t5"]);
    assert_eq!(run(&m, &["host/tests/f1/s2.sh"]), ["scenario:f1/s2"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// A program of the user workspace: its host tests, the scripts that build or start it, the ktests whose file starts
/// it. The workspace's lock reaches every member and, as every image carries its programs, every scenario.
#[test]
fn a_program_reaches_the_scripts_and_tests_that_start_it() {
    let (root, m) = fake("prog");
    let v = run(&m, &["user/prog/src/main.rs"]);
    // t5 waits for prog's own log line; its comment does not count.
    assert_eq!(v, ["host:prog::", "ktest:bb.prog", "scenario:f2/t2", "scenario:f2/t4", "scenario:f2/t5", "scenario:f3/u"]);
    let v = run(&m, &["user/Cargo.lock"]);
    has(&v, &["host:prog::", "ktest:bb.prog", "scenario:f1/s1", "scenario:f3/u"]);
    lacks(&v, &["host:a::", "ktest:aa.one", "ktest:bb.x"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// Named repo paths: an `include_str!` is a build input of its crate, a path a test opens reaches that crate's
/// host tests, a path a script names that script, a path the image builder names everything.
#[test]
fn named_paths_reach_their_readers() {
    let (root, m) = fake("paths");
    let v = run(&m, &["user/data/inc.txt"]);
    has(&v, &["host:b::", "host:kernel::", "ktest:bb.x"]);
    lacks(&v, &["host:a::"]);
    assert_eq!(run(&m, &["plan/hw/t.bin"]), ["host:d::"]);
    assert_eq!(run(&m, &["user/data/thing.txt"]), ["scenario:f2/t3"]);
    let v = run(&m, &["user/c/hello.c"]);
    has(&v, &["ktest:aa.one", "ktest:ul.bb.pipe", "scenario:f1/s1", "scenario:f2/t3"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// The kernel, the loader and the root files reach every ktest and every scenario; the root manifest and lock also
/// every root package's host tests.
#[test]
fn the_kernel_and_the_root_files_reach_everything() {
    let (root, m) = fake("all");
    for f in ["kernel/src/main.rs", "boot/x.rs", "Cargo.lock", ".cargo/config.toml", "rust-toolchain.toml"] {
        let v = run(&m, &[f]);
        has(&v, &["ktest:aa.one", "ktest:dd.y", "ktest:ul.bb.jobs", "scenario:f1/s1", "scenario:f2/t2", "scenario:f3/u"]);
    }
    has(&run(&m, &["Cargo.lock"]), &["host:a::", "host:d::", "host:m::"]);
    lacks(&run(&m, &["Cargo.lock"]), &["host:prog::"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// A ktest!(..) through a macro of the file is read at the macro's calls; one through a name this reader cannot see
/// is an unknown line whenever its crate is reached, never left out.
#[test]
fn macro_registrations_are_read_or_named_unknown() {
    let (root, m) = fake("macro");
    let v = run(&m, &["crates/m/src/bb.rs"]);
    has(&v, &["host:m::", "ktest:ul.bb.pipe", "ktest:ul.bb.jobs"]);
    let v = run(&m, &["crates/c/src/lib.rs"]);
    has(&v, &["host:c::", "unknown: crates/c/src/lib.rs, run the area's tests"]);
    lacks(&v, &["ktest:cc.hidden"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// No change set prints nothing: a file no rule places is unknown, a document no test reads is `none:`; a deleted
/// file still belongs to its crate; the lines are sorted and each once.
#[test]
fn nothing_is_left_silent() {
    let (root, m) = fake("silent");
    assert_eq!(run(&m, &["host/other/x.py"]), ["unknown: host/other/x.py, run the area's tests"]);
    assert_eq!(run(&m, &["docs/a.md"]), ["none: docs/a.md (no test reads it)"]);
    assert_eq!(run(&m, &["host/other/gone.sh"]), ["unknown: host/other/gone.sh, run the area's tests"]);
    has(&run(&m, &["crates/a/src/gone.rs"]), &["host:a::", "ktest:aa.one"]);
    let v = run(&m, &["crates/b/src/lib.rs", "docs/a.md", "crates/b/src/lib.rs", "crates/b/src/progs.rs"]);
    let mut sorted = v.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(v, sorted);
    assert!(run(&m, &[]).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// A metadata answer cargo would not write is an error, not a smaller map.
#[test]
fn a_bad_metadata_answer_is_an_error() {
    let root = std::env::temp_dir().join(format!("xt-affected-bad-{}", std::process::id()));
    let e = |j: &str| Map::build(&root, &[], &[(".", j.to_string())]).err().unwrap_or_default();
    assert!(e("{}").contains("no list packages"), "{}", e("{}"));
    assert!(e("not json").contains("cargo metadata of ."));
    let out = r#"{"packages":[{"name":"x","manifest_path":"/elsewhere/x/Cargo.toml","dependencies":[],"targets":[]}]}"#;
    assert!(e(out).contains("outside the repo"), "{}", e(out));
    let r = root.display();
    let two = format!(r#"{{"packages":[{{"name":"x","manifest_path":"{r}/x/Cargo.toml","dependencies":[],"targets":[]}}]}}"#);
    let err = Map::build(&root, &[], &[(".", two.clone()), ("user", two)]).err().unwrap_or_default();
    assert!(err.contains("in two workspaces"), "{err}");
}

/// The real tree: an ext4 change reaches its crate and its ktests; the registry has the names a plain scan misses
/// (the macro-registered busybox cases, a test beside the ktest macro's own definition); every Run class names a
/// script that is there; bitsmcp's scenarios name it as a program. It needs a git work tree (`Map::load` lists the
/// files through git): in an exported copy of the sources it is red, never passed over.
#[test]
fn the_real_tree() {
    let root = crate::util::root();
    let m = Map::load(&root).unwrap();
    let v = run(&m, &["crates/fs-ext4/src/lib.rs"]);
    has(&v, &["host:fs-ext4::", "host:kernel::"]);
    assert!(v.iter().any(|l| l.starts_with("ktest:fs.")), "{v:?}");
    assert!(!v.iter().any(|l| l.starts_with("unknown:")), "{v:?}");
    let names: BTreeSet<&str> = m.regs.iter().flat_map(|(_, _, r)| r.regs.iter().map(|g| g.name.as_str())).collect();
    for n in ["mm.as.spurious_per_thread", "ul.bb.pipeline", "kreg.ktest_names_unique"] {
        assert!(names.contains(n), "{n} not registered");
    }
    assert!(names.len() > 1500, "{} names", names.len());
    for (f, _, r) in &m.regs {
        assert!(!r.unread, "{f}: registers through a shape the reader does not know");
        for run in r.regs.iter().filter_map(|g| g.run.as_deref()).filter(|r| !r.starts_with(crate::ledger::GATE_PREFIX)) {
            assert!(root.join(format!("host/tests/{run}.sh")).is_file(), "{f}: Run(\"{run}\") has no script");
        }
    }
    assert!(m.scripts.len() > 150, "{} scripts", m.scripts.len());
    has(&run(&m, &["user/services/bitsmcp/src/main.rs"]), &["host:bitsmcp::", "scenario:mcp/60-service"]);
    // The map's ktests are the register's (testreg::scan_ktest, which `tests list` prints), and every line is in the
    // register's form: a test line reads back as its identity, a host line is the prefix of its package's.
    let register: BTreeSet<String> = crate::testreg::scan_ktest::scan(&root).unwrap().into_iter().map(|f| f.name).collect();
    assert_eq!(names.iter().map(|n| n.to_string()).collect::<BTreeSet<_>>(), register, "the map and the register read other ktests");
    for l in affected(&m, &["crates/fs-ext4/src/lib.rs".to_string(), "host/tests/fs/20-block.sh".to_string()]).unwrap() {
        match &l {
            Line::Test(id) => assert_eq!(TestId::parse(&l.to_string()).as_ref(), Ok(id)),
            Line::Host(p) => assert!(TestId::Host { krate: p.clone(), target: "src/lib.rs".into(), path: "t".into() }.to_string().starts_with(&l.to_string())),
            other => panic!("{other}"),
        }
    }
}

/// Every source of the image builder (host/xtask/src/image*.rs, package.rs and package/, their tests aside) is an image
/// source: a repo path it names goes into every image, so a change there reaches every ktest and scenario.
#[test]
fn every_image_builder_file_is_an_image_source() {
    let src = crate::util::root().join("host/xtask/src");
    let mut seen = 0;
    for e in std::fs::read_dir(&src).unwrap() {
        let n = e.unwrap().file_name().into_string().unwrap();
        if (n.starts_with("image") || n.starts_with("package")) && n.ends_with(".rs") && !n.ends_with("_tests.rs") {
            let f = format!("host/xtask/src/{n}");
            assert!(IMAGE_SOURCES.iter().any(|s| f.starts_with(s)), "{f} is not in IMAGE_SOURCES");
            seen += 1;
        }
    }
    assert!(seen >= 5, "{seen} image builder files");
}

/// The map's workspaces are the gate's host steps' folders (the one table) and the untested abi-tests workspace.
#[test]
fn the_workspaces_are_the_host_steps_folders() {
    let ws = graph::workspaces();
    for h in crate::suite::host_steps::HOST_STEPS {
        assert!(ws.contains(&(h.dir, true)), "{}", h.dir);
    }
    assert_eq!(ws.iter().filter(|(_, t)| !t).map(|(w, _)| *w).collect::<Vec<_>>(), ["user/abi-tests/rust"]);
    assert_eq!(ws.iter().map(|(w, _)| *w).collect::<BTreeSet<_>>().len(), ws.len(), "a folder twice");
}

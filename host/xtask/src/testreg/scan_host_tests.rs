//! Host tests of the host listing.
use super::*;

const JSON: &str = r#"   Compiling hidparse v0.1.0
     Running unittests src/lib.rs (target/debug/build/hidparse/1/out/hidparse-1)
{ "type": "suite", "event": "discovery" }
{ "type": "test", "event": "discovered", "name": "tests::a", "ignore": false, "ignore_message": "", "source_path": "crates/hidparse/src/tests.rs", "start_line": 4, "start_col": 4, "end_line": 4, "end_col": 5 }
{ "type": "test", "event": "discovered", "name": "tests::sweep", "ignore": true, "ignore_message": "needs the pool", "source_path": "crates/hidparse/src/tests.rs", "start_line": 9, "start_col": 4, "end_line": 9, "end_col": 9 }
{ "type": "suite", "event": "completed", "tests": 2, "benchmarks": 0, "total": 2, "ignored": 1 }
   Doc-tests hidparse
{ "type": "test", "event": "discovered", "name": "crates/hidparse/src/lib.rs - (line 3)", "ignore": false, "ignore_message": "", "source_path": "crates/hidparse/src/lib.rs", "start_line": 3, "start_col": 0, "end_line": 0, "end_col": 0 }
"#;

fn step() -> &'static HostStep {
    &HOST_STEPS[0]
}

fn scratch(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("xt-scanhost-{what}-{}", std::process::id()));
    crate::util::unstick(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The nightly's JSON listing: each test with its source line, its ignore, and its doc line from there.
#[test]
fn a_json_listing_names_each_test_its_source_and_its_doc_line() {
    let root = scratch("json");
    std::fs::create_dir_all(root.join("crates/hidparse/src")).unwrap();
    std::fs::write(root.join("crates/hidparse/src/tests.rs"), "use super::*;\n/// Reads a report.\n#[test]\nfn a() {}\n\n/// Judges time: a bound of the host.\n/// \n#[test]\nfn sweep() {}\n").unwrap();
    std::fs::write(root.join("crates/hidparse/src/lib.rs"), "//! The HID parser.\n//!\n//! ```\n//! assert!(true);\n//! ```\n").unwrap();
    let l = parse_listing(JSON, step(), &root);
    assert!(l.lost.is_empty(), "{:?}", l.lost);
    let mut t = l.tests;
    assert_eq!(t.len(), 3);
    add_proves(&mut t, &root, &mut Sources::default()).unwrap();
    let ids: Vec<String> = t.iter().map(|x| x.id.to_string()).collect();
    assert_eq!(ids, ["host:hidparse::src/lib.rs::tests::a", "host:hidparse::src/lib.rs::tests::sweep", "host:hidparse::doc:crates/hidparse/src/lib.rs::(line 3)"]);
    assert_eq!((t[0].proves.as_deref(), t[0].ignored.as_deref(), t[0].judges_time), (Some("Reads a report."), None, false));
    assert_eq!((t[1].proves.as_deref(), t[1].ignored.as_deref(), t[1].judges_time), (Some("Judges time: a bound of the host."), Some("needs the pool"), true));
    assert_eq!(t[2].proves.as_deref(), Some("The HID parser."));
    crate::util::unstick(&root);
}

/// The stable toolchain's plain listing names no source: a function found once in the step's folder gives the doc
/// line, one found twice gives none.
#[test]
fn a_plain_listing_finds_the_doc_line_by_a_name_found_once() {
    let root = scratch("plain");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "/// Once.\n#[test]\nfn only() {}\n/// One.\nfn twice() {}\nmod m {\n    /// Two.\n    fn twice() {}\n}\n").unwrap();
    let listing = "     Running unittests src/lib.rs (/x/target/atspid-test/debug/deps/atspid-1)\nonly: test\nm::twice: test\n\n2 tests, 0 benchmarks\n";
    let mut t = parse_listing(listing, &HOST_STEPS[2], &root).tests;
    add_proves(&mut t, &root, &mut Sources::default()).unwrap();
    assert_eq!(t[0].id.to_string(), "host:atspid::src/lib.rs::only");
    assert_eq!((t[0].proves.as_deref(), t[1].proves.as_deref()), (Some("Once."), None));
    crate::util::unstick(&root);
}

/// A listed test the listing cannot name (no crate, a line that does not read, no name) is kept as lost, one for each:
/// the lint turns it red instead of the register missing it.
#[test]
fn a_listed_test_that_cannot_be_named_is_lost_not_dropped() {
    let listing = "only: test\n     Running unittests src/lib.rs (/v/target/debug/deps/bitsmusik-44426455d4112e30)\nt: test\n\
        { \"type\": \"test\", \"event\": \"discovered\", \"name\": \n{ \"type\": \"test\", \"event\": \"discovered\" }\n";
    let l = parse_listing(listing, step(), Path::new("/r"));
    assert!(l.tests.is_empty());
    assert_eq!(l.lost.len(), 4, "{:?}", l.lost);
    assert!(l.lost[0].contains("only of no binary") && l.lost[1].contains("t of src/lib.rs"), "{:?}", l.lost);
}

/// A manifest names its workspace members and its package.
#[test]
fn manifests_name_their_members_and_packages() {
    let ws = "[workspace]\nresolver = \"2\"\nmembers = [\n  \"crates/a\", # one\n  \"b\",\n]\ndefault-members = [\"x\"]\n";
    assert_eq!(array(ws, "members"), ["crates/a", "b"]);
    assert_eq!(array("[workspace]\n", "members"), Vec::<String>::new());
    assert_eq!(package_name("[package]\nname = \"bits-a\"\nversion = \"1\"\n[dependencies]\nname = \"no\"\n").as_deref(), Some("bits-a"));
    assert_eq!(package_name("[workspace]\nmembers = []\n"), None);
}

/// A package with tests that no step names, found anywhere in the tree but in build trees; a package inside another
/// counts for itself.
#[test]
fn a_package_no_step_runs_is_found() {
    let root = scratch("uncov");
    for (dir, name) in [(".", "root"), ("user", ""), ("user/services/atspid", "atspid"), ("user/services/portald", "portald"), ("user/services/ctxd", "ctxd"), ("user/services/bitscomp", "bitscomp")] {
        let toml = if name.is_empty() || name == "root" { "[workspace]\nmembers = []\n".to_string() } else { format!("[package]\nname = \"{name}\"\n[workspace]\n") };
        std::fs::create_dir_all(root.join(dir)).unwrap();
        std::fs::write(root.join(dir).join("Cargo.toml"), toml).unwrap();
    }
    let pkg = |dir: &str, name: &str, src: &str| {
        std::fs::create_dir_all(root.join(dir).join("src")).unwrap();
        std::fs::write(root.join(dir).join("Cargo.toml"), format!("[package]\nname = \"{name}\"\n")).unwrap();
        std::fs::write(root.join(dir).join("src/lib.rs"), src).unwrap();
    };
    pkg("crates/lonely", "lonely", "#[test]\nfn a() {}\n    #[test]\n    fn b() {}\n");
    pkg("crates/lonely/inner", "inner", "#[test]\nfn c() {}\n");
    pkg("crates/quiet", "quiet", "fn no_tests() {}\n");
    pkg("crates/x/target/debug/build/y", "built", "#[test]\nfn d() {}\n");
    let u = uncovered(&root).unwrap();
    let got: Vec<(&str, usize)> = u.iter().map(|(n, _, c)| (n.as_str(), *c)).collect();
    assert_eq!(got, [("inner", 1), ("lonely", 2)]);
    crate::util::unstick(&root);
}

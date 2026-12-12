use super::*;
use crate::suite::host_steps::Covers;
use crate::testreg::id::TestId;
use crate::testreg::libtest::{Seen, Tracker};

fn art(kind: &str, test: bool, doctest: bool, exe: Option<&str>) -> String {
    let exe = exe.map_or("null".to_string(), |e| format!("\"{e}\""));
    format!(
        "{{\"reason\":\"compiler-artifact\",\"package_id\":\"path+file:///r/crates/x#0.1.0\",\"manifest_path\":\"/r/crates/x/Cargo.toml\",\
         \"target\":{{\"kind\":[\"{kind}\"],\"crate_types\":[\"{kind}\"],\"name\":\"x\",\"src_path\":\"/r/crates/x/src/lib.rs\",\"edition\":\"2024\",\
         \"doctest\":{doctest},\"test\":true}},\"profile\":{{\"opt_level\":\"0\",\"debuginfo\":2,\"test\":{test}}},\"features\":[],\
         \"filenames\":[\"/r/target/debug/x\"],\"executable\":{exe},\"fresh\":true}}"
    )
}

/// Of cargo's JSON lines only the test builds with an executable are test binaries (a library's, a program's, an
/// integration test's); an example, a build script, a plain library build and the other messages are not. A test
/// build of a library with doc tests counts one `Doc-tests` block.
#[test]
fn the_build_names_exactly_the_test_binaries() {
    let lines = [
        art("lib", true, true, Some("/r/target/debug/build/x/1/out/x-1")),
        art("bin", true, false, Some("/r/target/debug/build/x/2/out/x-2")),
        art("test", true, false, Some("/r/target/debug/build/x/3/out/it-3")),
        art("example", false, false, Some("/r/target/debug/examples/ex")),
        art("custom-build", false, false, None),
        art("lib", false, true, None),
        "{\"reason\":\"build-script-executed\",\"package_id\":\"x\",\"linked_libs\":[],\"linked_paths\":[],\"cfgs\":[],\"env\":[],\"out_dir\":\"/o\"}".into(),
        "{\"reason\":\"build-finished\",\"success\":true}".into(),
    ];
    let b = parse_artifacts(&lines.join("\n")).unwrap();
    let want: Vec<PathBuf> = ["x-1", "x-2"].iter().map(|f| PathBuf::from(format!("/r/target/debug/build/x/{}/out/{f}", &f[2..]))).collect();
    assert_eq!(b.exes[..2], want[..]);
    assert_eq!(b.exes[2], PathBuf::from("/r/target/debug/build/x/3/out/it-3"));
    assert_eq!((b.exes.len(), b.doc_libs), (3, 1));
    assert!(parse_artifacts("{\"reason\":").is_err(), "a line that does not read is an error, not a binary less");
}

/// Real `Running` lines of the W58 gate log: the binary a recorded start names gets the line whose path is its, and
/// the key its tests are recorded under (the Tracker reads the same line to the same crate and target).
#[test]
fn a_recorded_start_gets_its_running_line_and_key() {
    let headers = [
        "     Running unittests src/lib.rs (target/debug/build/acpi/e5a5b30afda7f4a8/out/acpi-e5a5b30afda7f4a8)",
        "     Running tests/drm_trace.rs (target/debug/build/amdgpu/26cb8f98d38ff0c1/out/drm_trace-26cb8f98d38ff0c1)",
        "     Running tests/vorrang.rs (/w/target/ctxd-check/debug/build/ctxd/4ad8f5a2d3bd5544/out/vorrang-4ad8f5a2d3bd5544)",
        "     Running tests/bridge.rs (/x/target/atspid-test/debug/deps/bridge-d3818edd56b0a9d0)",
    ];
    let cases = [
        ("/r", "/r/target/debug/build/amdgpu/26cb8f98d38ff0c1/out/drm_trace-26cb8f98d38ff0c1", None, 1, "amdgpu::tests/drm_trace.rs"),
        ("/r", "/r/target/debug/build/acpi/e5a5b30afda7f4a8/out/acpi-e5a5b30afda7f4a8", None, 0, "acpi::src/lib.rs"),
        ("/w/user/services/ctxd", "/w/target/ctxd-check/debug/build/ctxd/4ad8f5a2d3bd5544/out/vorrang-4ad8f5a2d3bd5544", None, 2, "ctxd::tests/vorrang.rs"),
        ("/x/a", "/x/target/atspid-test/debug/deps/bridge-d3818edd56b0a9d0", Some("atspid"), 3, "atspid::tests/bridge.rs"),
    ];
    for (cwd, exe, one, h, key) in cases {
        let args = format!("/pkg\0{exe}\0");
        let env = b"A=1\0CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER=sh r d\0B=x=y\0CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUNNER=sh r d\0";
        let b = bin_of(args.as_bytes(), env, &headers, Path::new(cwd), one).unwrap();
        assert_eq!((b.header.as_str(), b.key.as_str(), b.cwd.as_path()), (headers[h], key, Path::new("/pkg")));
        let kv = |k: &str, v: &str| (OsString::from(k), OsString::from(v));
        assert_eq!(b.env, [kv("A", "1"), kv("B", "x=y")], "the runners leave, a value with = stays whole");
        let mut tr = Tracker::new(one);
        assert_eq!(tr.line(&b.header), Some(Seen::Binary));
        let Ok(TestId::Host { krate, target, .. }) = tr.id_of("t") else { panic!("{key}") };
        assert_eq!(format!("{krate}::{target}"), key);
    }
    let lost = bin_of(b"/pkg\0/r/target/debug/other\0", b"", &headers, Path::new("/r"), None);
    assert!(lost.unwrap_err().contains("without a `Running` line"));
}

/// libtest's last `--list` line counts tests and benchmarks, in the singular too; a listing without it counts nothing.
#[test]
fn the_listing_counts_tests_and_benchmarks() {
    assert_eq!(listed_count("a: test\nb: test\n\n2 tests, 0 benchmarks\n"), Some(2));
    assert_eq!(listed_count("a: test\n\n1 test, 0 benchmarks\n"), Some(1));
    assert_eq!(listed_count("0 tests, 1 benchmark\n"), Some(1));
    assert_eq!(listed_count("a: test\n"), None);
}

/// A package of its own outside every workspace (a library with a unit test and a doc test, an integration test that
/// writes its folder and environment, an example), built as a step builds.
fn fake_step(root: &Path) -> Command {
    let mut c = crate::util::cargo(root);
    c.current_dir(root.join("fake")).args(["test", "--offline"]).env("CARGO_TARGET_DIR", root.join("fake-target"));
    c
}

const FAKE: HostStep = HostStep { name: "fake tests", what: "cargo test (a fake package)", dir: "fake", covers: Covers::WorkspaceBut(&[]), one_crate: None, mk: fake_step };

const DUMP: &str = r#"#[test]
fn dump() {
    let Some(out) = std::env::var_os("XT_DUMP") else { return };
    let mut v: Vec<String> = std::env::vars().filter(|(k, _)| k != "XT_DUMP").map(|(k, v)| format!("{k}={v}")).collect();
    v.sort();
    std::fs::write(out, format!("{}\n{}\n", std::env::current_dir().unwrap().display(), v.join("\n"))).unwrap();
}
"#;

/// The build and the record pass on real cargo: the same binaries, each with cargo's `Running` line, and started from
/// the record with the folder and environment `cargo test` gives it (the test binary writes both, once under cargo
/// test and once from the record: they are the same); its listing counts its tests and gives an interim run its skips.
#[test]
fn a_recorded_binary_starts_as_cargo_starts_it() {
    let root = std::env::temp_dir().join(format!("xt-hostbins-{}", std::process::id()));
    crate::util::unstick(&root);
    let pkg = root.join("fake");
    std::fs::create_dir_all(pkg.join("src")).unwrap();
    std::fs::create_dir_all(pkg.join("tests")).unwrap();
    std::fs::create_dir_all(pkg.join("examples")).unwrap();
    std::fs::write(pkg.join("Cargo.toml"), "[package]\nname = \"fake-bins\"\nversion = \"0.3.1\"\nedition = \"2021\"\n\n[workspace]\n").unwrap();
    std::fs::write(pkg.join("src/lib.rs"), "/// ```\n/// assert_eq!(fake_bins::one(), 1);\n/// ```\npub fn one() -> u32 { 1 }\n#[test]\nfn a() {}\n#[test]\nfn b() {}\n").unwrap();
    std::fs::write(pkg.join("tests/env.rs"), DUMP).unwrap();
    std::fs::write(pkg.join("examples/ex.rs"), "fn main() {}\n").unwrap();
    let built = build(&root, &FAKE).unwrap();
    assert_eq!((built.exes.len(), built.doc_libs), (2, 1), "{built:?}");
    let bins = record(&root, &FAKE).unwrap();
    assert!(starts_dir(&root, &FAKE).parent().is_some_and(Path::is_dir) && !starts_dir(&root, &FAKE).exists(), "the starts' files are gone once read");
    let mut a = built.exes.clone();
    let mut b: Vec<PathBuf> = bins.iter().map(|b| b.exe.clone()).collect();
    a.sort();
    b.sort();
    assert_eq!(a, b);
    let keys: Vec<&str> = bins.iter().map(|b| b.key.as_str()).collect();
    assert_eq!(keys, ["fake-bins::src/lib.rs", "fake-bins::tests/env.rs"]);
    assert!(bins[0].header.starts_with("     Running unittests src/lib.rs (") && bins[1].header.starts_with("     Running tests/env.rs ("));
    // An interim run: the listings, each after its `Running` line, give `stable::host_skips` what cargo's
    // `--tests -- --list` gave it; the `--skip`s reach every binary and its listed count follows them.
    let listings: Vec<(String, usize)> = bins.iter().map(|b| list(b, &[]).unwrap()).collect();
    assert_eq!((listings[0].1, listings[1].1), (2, 1));
    let st = crate::stable::parse("host:fake-bins::src/lib.rs::a\n").unwrap();
    let text: Vec<&str> = listings.iter().map(|(t, _)| t.as_str()).collect();
    let (skip, n) = crate::stable::host_skips(&text.join("\n"), &st);
    assert_eq!((skip.as_slice(), n), (&["--exact".to_string(), "--skip".into(), "a".into()][..], 1));
    assert_eq!((list(&bins[0], &skip).unwrap().1, list(&bins[1], &skip).unwrap().1), (1, 1));
    let under_cargo = root.join("under-cargo.txt");
    let st = fake_step(&root).args(["--test", "env"]).env("XT_DUMP", &under_cargo).output().unwrap();
    assert!(st.status.success(), "{}", String::from_utf8_lossy(&st.stderr));
    let replayed = root.join("replayed.txt");
    let st = bins[1].command(&[]).env("XT_DUMP", &replayed).output().unwrap();
    assert!(st.status.success());
    let (c, r) = (std::fs::read_to_string(&under_cargo).unwrap(), std::fs::read_to_string(&replayed).unwrap());
    assert_eq!(r, c);
    assert!(c.starts_with(&format!("{}\n", pkg.display())) && c.contains("\nCARGO_PKG_NAME=fake-bins\n") && c.contains("\nCARGO_PKG_VERSION=0.3.1\n"));
    crate::util::unstick(&root);
}

/// A library with `doctest = false` is named by its package, and the doc run leaves it out as `cargo test` did: out of
/// a `--workspace` command by `--exclude`, out of a package list by its `-p`; the step's folder, environment and
/// libtest arguments stay.
#[test]
fn the_doc_run_is_the_steps_command_without_doc_tests_turned_off() {
    let off = art("lib", true, false, Some("/r/target/debug/build/x/4/out/x-4")).replace("crates/x#0.1.0", "boot/bitsboot#0.1.0");
    let b = parse_artifacts(&off).unwrap();
    assert_eq!((b.doc_libs, b.doc_off.clone()), (0, vec!["bitsboot".to_string()]));
    assert_eq!(package_name("path+file:///r/user/tools/x#bitsrun@0.2.0"), Ok("bitsrun".into()));
    assert!(package_name("no-hash").is_err());
    let args = |c: &Command| c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
    let mut ws = Command::new("cargo");
    ws.current_dir("/r").args(["test", "--workspace", "--exclude", "kernel"]).env("BITSOS_GATE", "1").env_remove("RUSTUP_TOOLCHAIN");
    let d = doc_command(&ws, &["bitsboot".into()], &["--skip".into(), "t".into()]);
    assert_eq!(args(&d), ["test", "--workspace", "--exclude", "kernel", "--exclude", "bitsboot", "--doc", "--", "--skip", "t"]);
    assert_eq!(d.get_current_dir(), Some(Path::new("/r")));
    let envs: Vec<_> = d.get_envs().collect();
    assert_eq!(envs, [(OsStr::new("BITSOS_GATE"), Some(OsStr::new("1"))), (OsStr::new("RUSTUP_TOOLCHAIN"), None)]);
    let mut pk = Command::new("cargo");
    pk.args(["test", "-p", "a", "-p", "bitsboot", "-p", "c"]);
    assert_eq!(args(&doc_command(&pk, &["bitsboot".into()], &[])), ["test", "-p", "a", "-p", "c", "--doc"]);
}

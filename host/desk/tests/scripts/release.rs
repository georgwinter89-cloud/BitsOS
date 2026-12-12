use crate::common::*;
use std::process::Command;

const URL: &str = "https://github.com/example/werk.git";

/// The fake update-release: it notes its arguments and the release flags, says what the real one says when it
/// succeeds (a debug kernel with KERNEL_PROFILE), or fails with CARGO_FAIL.
const CARGO: &str = r#"echo "$* fw=${V2_FW_EXTRA-}/${V2_FW_STRICT-} key=${BITSOS_UPDATE_PUBKEY_FILE-unset}" >>"$CALLS"
echo "fake: update-release $*"
[ -z "${CARGO_FAIL:-}" ] || { echo "error: the build failed"; exit 1; }
n=$4
echo "kernel:   /wt/target/xtask/${KERNEL_PROFILE:-kernel-release-plain}"
echo "update-release: verified: version $n signed by 611f 75b7 c9ac 1066, 4 files"
case " $* " in *" --publish "*) echo "update-release: version-$n published to example/werk" ;; esac"#;

/// A checkout with main one commit ahead of int/gp, int-gp as its worktree on int/gp, the werkstatt remote on a
/// GitHub address that git rewrites to a local bare repository, the notes, the fake scan, gh and cargo.
fn setup(tag: &str) -> Tmp {
    let t = Tmp::new(tag);
    t.repo("checkout", &[("a.txt", "a\n")]);
    t.git("checkout", &["branch", "int/gp"]);
    t.commit("checkout", &[("a.txt", "b\n")], "on main");
    t.git("", &["init", "--quiet", "--bare", "werk.git"]);
    t.git("checkout", &["remote", "add", "werkstatt", URL]);
    t.git("checkout", &["config", &format!("url.{}.insteadOf", t.s("werk.git")), URL]);
    t.git("checkout", &["worktree", "add", "--quiet", &t.s("int-gp"), "int/gp"]);
    std::fs::write(t.p("base/desk/release/wasistneu-189.txt"), "Was ist neu in Version 189:\n- x\n").unwrap();
    std::fs::write(t.p("base/desk/desk-secret-scan.py"), "import os\nprint(f\"added lines 3 values 1 hits {os.environ.get('SCAN_HITS', '0')}\")\n").unwrap();
    t.fake("gh", "echo \"$*\" >>\"$CALLS.gh\"\nprintf 'version-187\\nversion-188\\nv2026-11-20\\n'");
    t.fake("cargo", CARGO);
    t
}

fn release(t: &Tmp, args: &[&str]) -> Command {
    let mut all = vec![script("release.sh")];
    all.extend(args.iter().map(|s| s.to_string()));
    let refs: Vec<&str> = all.iter().map(String::as_str).collect();
    let mut c = t.bash(&refs);
    c.env("CALLS", t.p("calls")).env("BITSOS_UPDATE_PUBKEY_FILE", "/test/key.pub");
    c
}

fn calls(t: &Tmp) -> String {
    std::fs::read_to_string(t.p("calls")).unwrap_or_default()
}

fn pushed(t: &Tmp) -> String {
    t.git("werk.git", &["for-each-ref", "--format=%(refname:short) %(objectname)"])
}

/// Each step is printed before its command runs.
fn printed_before(out: &str, step: &str, output: &str) -> bool {
    match (out.find(step), out.find(output)) {
        (Some(a), Some(b)) => a < b,
        _ => false,
    }
}

/// The dry run checks the number against gh, fast-forwards int/gp to main, runs update-release without --publish in
/// the release environment (Gaming-PC firmware, strict, no test key) and logs it with its commit; nothing is pushed.
#[test]
fn the_dry_run_moves_int_gp_and_logs_its_commit() {
    let t = setup("rel-dry");
    let main = t.git("checkout", &["rev-parse", "main"]);
    let (code, out) = run(release(&t, &["dry", "189"]));
    assert_eq!(code, 0, "{out}");
    assert_eq!(t.git("int-gp", &["rev-parse", "HEAD"]), main);
    let log = t.read("base/desk/release/dry-189.log");
    assert!(log.starts_with(&format!("desk: release commit {main}\n")) && log.contains("verified: version 189 signed by"), "{log}");
    let notes = t.s("base/desk/release/wasistneu-189.txt");
    assert_eq!(calls(&t), format!("xtask update-release --version 189 --notes {notes} --release fw=gaming-pc/1 key=unset\n"));
    assert!(printed_before(&out, "desk: step 1: check that 189 is above", "highest published version in example/werk: 188"), "{out}");
    assert!(printed_before(&out, "desk: step 3: fast-forward int/gp to main", "desk: step 4"), "{out}");
    assert!(printed_before(&out, "desk: step 5: dry run of version 189", "fake: update-release"), "{out}");
    assert!(pushed(&t).is_empty(), "the dry run pushed");
}

/// A number not above the published ones, or a failing update-release, stops the run at that step: nothing after
/// it runs.
#[test]
fn the_dry_run_stops_at_the_first_error() {
    let t = setup("rel-stop");
    std::fs::write(t.p("base/desk/release/wasistneu-188.txt"), "x\n").unwrap();
    let before = t.git("int-gp", &["rev-parse", "HEAD"]);
    let (code, out) = run(release(&t, &["dry", "188"]));
    assert!(code == 2 && out.contains("188 is not above 188") && !out.contains("step 2"), "{code}: {out}");
    assert_eq!(t.git("int-gp", &["rev-parse", "HEAD"]), before, "int/gp moved after a refusal");
    let mut c = release(&t, &["dry", "189"]);
    c.env("CARGO_FAIL", "1");
    let (code, out) = run(c);
    assert!(code == 2 && out.contains("step 5 (dry run of version 189") && out.contains("failed with exit 1"), "{code}: {out}");
    assert!(!out.contains("step 6") && !out.contains("dry run of version 189 done"), "{out}");
    let (code, out) = run(release(&t, &["dry", "190"]));
    assert!(code == 2 && out.contains("wasistneu-190.txt are missing"), "{code}: {out}");
}

/// An int/gp with a commit that main lacks is not fast-forwarded: the dry run stops at that step, makes no merge
/// commit and builds nothing.
#[test]
fn the_dry_run_refuses_a_diverged_int_gp() {
    let t = setup("rel-div");
    let own = t.commit("int-gp", &[("g.txt", "only on int/gp\n")], "only on int/gp");
    let (code, out) = run(release(&t, &["dry", "189"]));
    assert!(code == 2 && out.contains("step 3 (fast-forward int/gp to main) failed"), "{code}: {out}");
    assert_eq!(t.git("int-gp", &["rev-parse", "HEAD"]), own, "int/gp moved");
    assert!(calls(&t).is_empty() && !out.contains("step 4"), "update-release ran: {}", calls(&t));
}

/// Publishing refuses without a dry run of the same commit, without the secret scan and on a scan hit, before
/// anything is published or pushed.
#[test]
fn publishing_needs_the_dry_run_and_a_clean_scan() {
    let t = setup("rel-pub-no");
    let (code, out) = run(release(&t, &["publish", "189"]));
    assert!(code == 2 && out.contains("no dry run of version 189"), "{code}: {out}");
    let (code, out) = run(release(&t, &["dry", "189"]));
    assert_eq!(code, 0, "{out}");
    std::fs::remove_file(t.p("base/desk/desk-secret-scan.py")).unwrap();
    let (code, out) = run(release(&t, &["publish", "189"]));
    assert!(code == 2 && out.contains("desk-secret-scan.py is missing"), "{code}: {out}");
    std::fs::write(t.p("base/desk/desk-secret-scan.py"), "print('added lines 3 values 1 hits 1')\nprint('hit: token')\n").unwrap();
    let (code, out) = run(release(&t, &["publish", "189"]));
    assert!(code == 2 && out.contains("did not say hits 0"), "{code}: {out}");
    assert!(!calls(&t).contains("--publish") && pushed(&t).is_empty(), "published or pushed after a refusal: {}", calls(&t));
    t.commit("checkout", &[("a.txt", "c\n")], "later");
    t.git("int-gp", &["merge", "--quiet", "--ff-only", "main"]);
    std::fs::write(t.p("base/desk/desk-secret-scan.py"), "print('added lines 3 values 1 hits 0')\n").unwrap();
    let (code, out) = run(release(&t, &["publish", "189"]));
    assert!(code == 2 && out.contains("run the dry run again"), "{code}: {out}");
}

/// After a dry run, publish runs the scan, update-release --publish into its log, pushes int/gp, aktuell and main
/// to werkstatt and says what to tell Georg.
#[test]
fn publishing_publishes_and_pushes() {
    let t = setup("rel-pub");
    let (code, out) = run(release(&t, &["dry", "189"]));
    assert_eq!(code, 0, "{out}");
    let (code, out) = run(release(&t, &["publish", "189"]));
    assert_eq!(code, 0, "{out}");
    assert!(calls(&t).lines().filter(|l| l.contains("--publish")).count() == 1, "{}", calls(&t));
    assert!(t.read("base/desk/release/rel189-publish.log").contains("version-189 published to example/werk"));
    let main = t.git("checkout", &["rev-parse", "main"]);
    assert_eq!(pushed(&t), format!("aktuell {main}\nint/gp {main}\nmain {main}"));
    assert!(printed_before(&out, "secret scan of what main adds", "added lines 3 values 1 hits 0"), "{out}");
    assert!(out.contains("desk: tell Georg: version 189 is published to example/werk"), "{out}");
}

/// A dry run whose kernel is a debug build stops before it says done (versions up to 190 went out that way).
#[test]
fn the_dry_run_refuses_a_debug_kernel() {
    let t = setup("rel-debug");
    let mut c = release(&t, &["dry", "189"]);
    c.env("KERNEL_PROFILE", "kernel-plain");
    let (code, out) = run(c);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("check that the dry run built a release kernel") && !out.contains("dry run of version 189 done"), "{out}");
}

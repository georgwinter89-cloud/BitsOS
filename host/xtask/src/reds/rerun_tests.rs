//! Host tests of rule C1's reruns, with a scripted runner (no QEMU in a host test).
use super::*;
use crate::reds::derive::Role;
use crate::reds::derive::tests::rec;

fn red(id: &str, step: Option<&str>) -> Red {
    Red { id: TestId::parse(id).unwrap(), message: None, step: step.map(String::from), role: Role::Own }
}

/// Each kind of red runs alone its own way: a ktest in its gate boot, one a scenario's boot ran through that scenario,
/// a host test through its step with libtest's filter; a step does not run alone.
#[test]
fn every_kind_of_red_runs_alone_its_own_way() {
    assert_eq!(plan(&red("ktest:dp.fbdev.shot", Some("ktest release"))), Ok(How::Ktest { name: "dp.fbdev.shot".into(), step: "ktest release".into() }));
    assert_eq!(plan(&red("ktest:nv.boot.esp", Some("nv/43-boot-nvme"))), Ok(How::Scenario("nv/43-boot-nvme".into())));
    assert_eq!(plan(&red("scenario:rb/30-mirror", Some("scenario boots"))), Ok(How::Scenario("rb/30-mirror".into())));
    let host = "host:assist::tests/local.rs::a_tool_that_is_gone_or_a_door_that_turns_away_is_an_answer_for_the_model";
    assert_eq!(plan(&red(host, Some("user host tests"))), Ok(How::Host {
        step: "user host tests".into(),
        filter: "a_tool_that_is_gone_or_a_door_that_turns_away_is_an_answer_for_the_model".into(),
        exact: true
    }));
    assert_eq!(plan(&red("host:acpi::doc:src/lib.rs::Cst::read (line 12)", Some("host tests"))), Ok(How::Host {
        step: "host tests".into(),
        filter: "src/lib.rs - Cst::read (line 12)".into(),
        exact: false
    }));
    assert!(plan(&red("step:drop-bounds", Some("drop-bounds"))).unwrap_err().contains("Schritt"));
    assert!(plan(&red("ktest:a.b", Some("ktest nowhere"))).is_err());
    assert!(plan(&red("ktest:a.b", None)).is_err());
    assert!(plan(&red(host, Some("ktest"))).is_err());
}

/// A ktest alone gets its gate boot's conditions: the release kernel and its CONFIG lines, a filtered boot's network
/// card, CONFIG and QEMU arguments.
#[test]
fn a_ktest_alone_gets_its_boots_conditions() {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(ktest_args("dp.fbdev.shot", "ktest release"), Some(v(&["ktest", "dp.fbdev.shot", "--net", "virtio", "--config-extra", "ktest_hw=on;ktest_stack=48", "--release"])));
    assert_eq!(ktest_args("a.b", "ktest"), Some(v(&["ktest", "a.b", "--net", "virtio"])));
    assert_eq!(ktest_args("ab.signal.nmi_storm", "ktest nmi-storm"), Some(v(&["ktest", "ab.signal.nmi_storm", "--net", "none", "--", "-smp", "16"])));
    assert_eq!(ktest_args("rb.crash.nmi_nested", "ktest nmi-nested"), Some(v(&["ktest", "rb.crash.nmi_nested", "--net", "none", "--config-extra", "rb_nmi_nest=on;ktest_run=gate/nmi-nested"])));
    assert_eq!(ktest_args("a.b", "no such boot"), None);
    // The gate's plain boot is built from the same options: every test, virtio, no more devices or lines, debug.
    let plain = crate::suite::boot_opts_for("ktest").unwrap();
    assert_eq!((plain.filters, plain.net.as_str(), plain.extra.len(), plain.config.len()), (v(&[""]), "virtio", 0, 0));
    assert!(!plain.build.release && plain.exclude.is_empty() && plain.results.is_none() && plain.timeout == crate::ktest::DEFAULT_TIMEOUT_S);
}

/// Scripted trials: each call gives the next scripted outcome of the test it runs.
struct Scripted {
    script: BTreeMap<String, Vec<&'static str>>,
    calls: Vec<How>,
}

impl Runner for Scripted {
    fn run(&mut self, how: &How) -> Result<Vec<Rec>, String> {
        self.calls.push(how.clone());
        let n = self.calls.iter().filter(|h| *h == how).count() - 1;
        let mut out = Vec::new();
        for (id, outs) in &self.script {
            let mine = match how {
                How::Scenario(s) => id.ends_with(&format!("scenario:{s}")) || id.starts_with("ktest:nv."),
                How::Ktest { name, .. } => *id == format!("ktest:{name}"),
                How::Host { .. } => id.starts_with("host:"),
            };
            if mine {
                match outs[n] {
                    "error" => return Err("cannot start".into()),
                    "none" => {}
                    o => out.push(rec(id, o, None, (o == "fail").then_some("red again"))),
                }
            }
        }
        Ok(out)
    }

    fn written(&self) -> Result<Vec<crate::reds::life::RunRecs>, String> {
        Ok(vec![])
    }
}

/// Green 3 of 3 alone is a load red, 2 of 3 is real; reds that run the same way share each trial; a trial with no
/// record of the test or one that could not start is not green.
#[test]
fn three_greens_alone_are_load_and_anything_else_is_real() {
    let script = [
        ("ktest:dp.fbdev.shot", vec!["pass", "pass", "pass"]),
        ("ktest:mm.migrate.waiter_first", vec!["pass", "fail", "pass"]),
        ("scenario:nv/43-boot-nvme", vec!["pass", "pass", "fail"]),
        ("ktest:nv.boot.esp", vec!["pass", "none", "pass"]),
        ("host:a::src/lib.rs::t", vec!["pass", "error", "pass"]),
    ];
    let mut r = Scripted { script: script.into_iter().map(|(k, v)| (k.to_string(), v)).collect(), calls: vec![] };
    let reds = [
        red("ktest:dp.fbdev.shot", Some("ktest release")),
        red("ktest:mm.migrate.waiter_first", Some("ktest")),
        red("scenario:nv/43-boot-nvme", Some("scenario boots")),
        red("ktest:nv.boot.esp", Some("nv/43-boot-nvme")),
        red("host:a::src/lib.rs::t", Some("host tests")),
        red("step:ledger", Some("ledger")),
    ];
    let refs: Vec<&Red> = reds.iter().collect();
    let t = trials(&refs, &mut r);
    let ok = |i: usize| t[i].as_ref().unwrap();
    assert!(is_load(ok(0)));
    assert!(!is_load(ok(1)) && greens(ok(1)) == 2);
    assert_eq!(ok(1)[1], Trial::Red(Some("red again".into())));
    assert!(!is_load(ok(2)) && greens(ok(2)) == 2);
    assert!(matches!(&ok(3)[1], Trial::NotRun(w) if w.contains("kein Ergebnis")));
    assert!(matches!(&ok(4)[1], Trial::NotStarted(w) if w == "cannot start"));
    assert!(!unproven(ok(3)) && unproven(ok(4)), "a run without the test's result is no excuse, one that did not start is");
    assert!(t[5].is_err());
    let scenario_runs = r.calls.iter().filter(|h| **h == How::Scenario("nv/43-boot-nvme".into())).count();
    assert_eq!(scenario_runs, 3, "the scenario and its boot's ktest share each trial");
    assert_eq!(r.calls.len(), 12);
    assert!(!is_load(&[Trial::Green, Trial::Green]), "fewer trials are no verdict");
}

/// A test's own record decides a trial, not the run's other tests.
#[test]
fn only_the_tests_own_record_decides() {
    let id = TestId::parse("ktest:dp.fbdev.shot").unwrap();
    let recs = [rec("ktest:dp.fbdev.shot_more", "fail", None, None), rec("ktest:dp.fbdev.shot", "pass", None, None)];
    assert_eq!(trial_of(&id, &recs), Trial::Green);
    assert_eq!(trial_of(&id, &[rec("ktest:dp.fbdev.shot", "ignored", None, None)]), Trial::NotRun("kein Ergebnis von ktest:dp.fbdev.shot im Lauf allein".into()));
}

/// The trials start through the path the binary had when `reds` started: a trial whose script rebuilds xtask (cargo
/// puts a new file at that path, the old one is deleted) leaves the next trials able to start. Here a fake xtask
/// answers its scenario and then replaces itself as cargo does; all three trials run and are green.
#[test]
fn the_trials_start_after_a_trial_rebuilt_xtask() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("xt-reds-rebuild-{}", std::process::id()));
    crate::util::unstick(&root);
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let exe = root.join("bin/xtask");
    let body = "#!/bin/sh\n\
        printf '{\"type\":\"test\",\"run\":\"r\",\"kind\":\"reds\",\"id\":\"scenario:%s\",\"result\":\"pass\"}\\n' \"$2\" >>\"$BITSOS_RESULTS\"\n\
        cp \"$0\" \"$0.new\" && rm \"$0\" && mv \"$0.new\" \"$0\"\n";
    std::fs::write(&exe, body).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ino = |p: &Path| std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(p).unwrap());
    let first = ino(&exe);
    let mut alone = Alone::new(&root, exe.clone());
    let reds = [red("scenario:wn/05-stage", Some("scenario boots"))];
    let refs: Vec<&Red> = reds.iter().collect();
    let t = trials(&refs, &mut alone);
    assert_eq!(t[0], Ok(vec![Trial::Green, Trial::Green, Trial::Green]), "every trial ran");
    assert_ne!(ino(&exe), first, "the fake did replace its file");
    crate::util::unstick(&root);
}

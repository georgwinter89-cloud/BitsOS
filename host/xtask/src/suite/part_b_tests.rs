//! Part B's steps and lists, without QEMU.
use super::*;
use crate::suite::host_steps::GATE_STEPS;
use crate::testreg::runs::FixedRun;
use std::time::Instant;

/// Part B's steps are the gate table's, from the sysroot to the ledger, in its order (the register and
/// `stable.txt` read the table); its verdicts are for those after the ledger's start.
#[test]
fn part_b_has_the_tables_steps_in_order() {
    let table: Vec<&str> = GATE_STEPS.iter().map(|s| s.name).collect();
    let from = table.iter().position(|s| *s == "sysroot").unwrap();
    let to = table.iter().position(|s| *s == "ledger").unwrap();
    assert_eq!(steps(), table[from..=to]);
    assert_eq!(steps()[..2], ["sysroot", "ledger start"]);
    assert_eq!(verdict_steps(), steps()[2..]);
}

/// The groups of a whole part B, as ktest_groups makes them: the plain area boots, the filtered boots, the release
/// area boots; each with one green boot whose start count tells it apart.
fn whole_plan() -> (Vec<&'static str>, Ran) {
    let (split, _) = ktest_split::boots(&BTreeSet::new());
    let mut steps_of: Vec<&'static str> = split.iter().map(|_| "ktest").collect();
    steps_of.extend(GATE_BOOTS.iter().map(|b| b.name));
    steps_of.extend(split.iter().map(|_| "ktest release"));
    let now = Instant::now();
    let boots = (0..steps_of.len()).map(|g| vec![Boot { name: format!("b{g}"), summary: Summary { started: Some((g as u32, String::new())), done: Some((0, 0, 0)), ..Summary::default() }, problems: vec![] }]).collect();
    let ran = Ran { boots, group_span: vec![Some((now, now)); steps_of.len()], scripts: vec![("fs/20-block".into(), (true, "ok".into()))], script_span: Some((now, now)) };
    (steps_of, ran)
}

fn starts(u: &[Summary]) -> Vec<u32> {
    u.iter().map(|s| s.started.as_ref().unwrap().0).collect()
}

/// Every step after the ledger's start but the ledger gets a verdict from the jobs, and the ledger's universe is the
/// plain and the release boots (both kernels, as the gate before W59), not the filtered boots.
#[test]
fn every_step_has_a_verdict_and_the_universe_both_kernels() {
    let (steps_of, ran) = whole_plan();
    let mut scripts = BTreeSet::new();
    let (v, universe) = verdicts(&steps_of, Ok(ran), &Ok(BTreeSet::new()), vec![], &mut scripts);
    let want: Vec<&str> = verdict_steps().into_iter().filter(|s| *s != "ledger").collect();
    assert_eq!(v.keys().copied().collect::<BTreeSet<_>>(), want.iter().copied().collect::<BTreeSet<_>>());
    assert!(v.values().all(|(_, r)| r.is_ok()), "{v:?}");
    let n = steps_of.len() as u32;
    let release: Vec<u32> = (n - 4..n).collect();
    assert_eq!(starts(&universe), [0, 1, 2, 3].into_iter().chain(release).collect::<Vec<_>>());
    assert_eq!(scripts, ["fs/20-block".to_string()].into());
}

/// A red release boot makes the release step red and leaves the plain step green; a red script makes the scenario
/// step red with its name.
#[test]
fn a_red_boot_or_script_makes_its_own_step_red() {
    let (steps_of, mut ran) = whole_plan();
    let last = steps_of.len() - 1;
    ran.boots[last][0].summary.fails.push(("rb.x".into(), "no".into()));
    ran.boots[last][0].problems.push("FAIL rb.x: no".into());
    ran.scripts.push(("nv/10-nvme".into(), (false, "exit 1".into())));
    let (v, _) = verdicts(&steps_of, Ok(ran), &Ok(BTreeSet::new()), vec![], &mut BTreeSet::new());
    assert_eq!(v["ktest release"].1, Err("ktest: red".into()));
    assert_eq!(v["ktest"].1, Ok(()));
    assert_eq!(v["scenario boots"].1, Err("nv/10-nvme: exit 1".into()));
}

/// The plan without the groups of the steps `drop` names (what an interim run that left their boots out has).
fn without(steps_of: Vec<&'static str>, ran: Ran, drop: &[&str]) -> (Vec<&'static str>, Ran) {
    fn pick<T>(v: Vec<T>, keep: &[bool]) -> Vec<T> {
        v.into_iter().zip(keep).filter(|(_, k)| **k).map(|(x, _)| x).collect()
    }
    let keep: Vec<bool> = steps_of.iter().map(|s| !drop.contains(s)).collect();
    (pick(steps_of, &keep), Ran { boots: pick(ran.boots, &keep), group_span: pick(ran.group_span, &keep), ..ran })
}

/// No plain group is red (the plain boots cannot leave out every test); a group whose boots are none is red, not a
/// pass; a filtered step an interim run left out has no verdict.
#[test]
fn a_missing_or_empty_group_is_red() {
    let (steps_of, ran) = whole_plan();
    let (cut, ran) = without(steps_of, ran, &["ktest", GATE_BOOTS[0].name]);
    let (v, universe) = verdicts(&cut, Ok(ran), &Ok(BTreeSet::new()), vec![], &mut BTreeSet::new());
    assert_eq!(v["ktest"].1, Err("the plain boots cannot leave out every test".into()));
    assert!(!v.contains_key(GATE_BOOTS[0].name), "{v:?}");
    assert_eq!(universe.len(), 4, "the release boots still");
    let (steps_of, mut ran) = whole_plan();
    let g = steps_of.iter().position(|s| *s == GATE_BOOTS[0].name).unwrap();
    ran.boots[g].clear();
    let (v, _) = verdicts(&steps_of, Ok(ran), &Ok(BTreeSet::new()), vec![], &mut BTreeSet::new());
    assert_eq!(v[GATE_BOOTS[0].name].1, Err(format!("{}: no boot ran", GATE_BOOTS[0].name)));
}

/// Jobs that could not run make red the steps that had jobs, the plain one and the scenario one; a step an interim
/// run left out is none of them.
#[test]
fn jobs_that_could_not_run_are_red_only_where_they_were_planned() {
    let (steps_of, _) = whole_plan();
    let cut: Vec<&'static str> = steps_of.iter().copied().filter(|s| *s != GATE_BOOTS[0].name).collect();
    let (v, u) = verdicts(&cut, Err("/proc/meminfo: gone".into()), &Ok(BTreeSet::new()), vec![], &mut BTreeSet::new());
    assert!(u.is_empty());
    assert!(!v.contains_key(GATE_BOOTS[0].name), "{v:?}");
    assert!(!v.contains_key("ledger"));
    for s in ["ktest", "ktest release", "scenario boots", GATE_BOOTS[1].name] {
        assert_eq!(v[s].1, Err("/proc/meminfo: gone".into()), "{s}");
    }
}

fn summary(skips: &[(&str, &str)], done: bool) -> Summary {
    Summary {
        skips: skips.iter().map(|(n, w)| (n.to_string(), w.to_string())).collect(),
        done: done.then_some((0, 0, skips.len() as u32)),
        ..Summary::default()
    }
}

/// The scripts the boots name are the union over every plain boot; a script one list has and the other has not is red
/// with its name, both ways; a boot that did not end only shows what it named.
#[test]
fn the_sources_list_is_checked_against_the_boots_both_ways() {
    let a = summary(&[("nv.a", "class Run(\"nv/10-nvme\") belongs to another run"), ("x.b", "class Program belongs to another run")], true);
    let b = summary(&[("fs.c", "class RunHw(\"fs/30-fat\") belongs to another run"), ("rb.d", "class Run(\"gate/nmi-nested\") belongs to another run")], true);
    let both: BTreeSet<String> = ["nv/10-nvme", "fs/30-fat"].map(String::from).into();
    assert_eq!(named_problems(&both, &[a.clone(), b.clone()]), Vec::<String>::new());
    let more: BTreeSet<String> = ["nv/10-nvme", "fs/30-fat", "cp/68-x"].map(String::from).into();
    assert_eq!(named_problems(&more, &[a.clone(), b.clone()]), ["cp/68-x: the sources' list names it, no boot did"]);
    let less: BTreeSet<String> = ["nv/10-nvme"].map(String::from).into();
    assert_eq!(named_problems(&less, &[a.clone(), b.clone()]), ["fs/30-fat: a boot names it, the sources' list did not, so it did not run"]);
    let cut = summary(&[("nv.a", "class Run(\"nv/10-nvme\") belongs to another run")], false);
    assert_eq!(named_problems(&more, &[cut]), Vec::<String>::new());
}

/// The sources' list of named scripts says what the register says: every scenario the register puts in the gate by a
/// class is in it, and every name in it with a script a QEMU run starts is a gate scenario of the register.
#[test]
fn the_named_scripts_are_the_registers() {
    let root = crate::util::root();
    let named = named_scripts(&root, &[]).unwrap();
    assert!(named.len() > 20, "{named:?}");
    let reg = crate::testreg::register::from_sources(&root).unwrap();
    let gate: BTreeSet<String> = reg
        .entries
        .iter()
        .filter(|e| e.runs == [FixedRun::Gate])
        .filter_map(|e| match &e.id {
            TestId::Scenario { folder, script } => Some(format!("{folder}/{script}")),
            _ => None,
        })
        .collect();
    for g in &gate {
        assert!(named.contains(g) || ALWAYS_IN_GATE.contains(&g.as_str()), "{g}");
    }
    for n in &named {
        let runs = script_of(&root, n).is_some_and(|s| !s.marks.minipc);
        assert_eq!(gate.contains(n), runs, "{n}");
    }
    // An interim run leaves a name's tests out of the boots: their scripts with them.
    let first = reg.entries.iter().find_map(|e| match &e.id {
        TestId::Ktest(n) if crate::testreg::runs::class_runs(&e.detail).ok().and_then(|c| c.named).is_some_and(|r| !r.starts_with("gate/")) => Some(n.clone()),
        _ => None,
    });
    let first = first.unwrap();
    assert!(named_scripts(&root, &[first.clone()]).unwrap().len() <= named.len(), "{first}");
}

/// The release boots run as MCP does (a release kernel, ktest_hw=on, 48 KiB of stack) and split as the plain boots
/// do: W59 split the one release boot of filter "" by area, so its filters are the split's, not [""].
#[test]
fn the_release_boots_run_as_mcp_does_split_as_the_plain_ones() {
    let (split, _) = ktest_split::boots(&BTreeSet::new());
    for sp in &split {
        let o = release_ktest_opts(&format!("ktest-release-{}", sp.name), &sp.filter);
        assert!(o.build.release);
        assert_eq!(o.config, ["ktest_hw=on", "ktest_stack=48"]);
        assert_eq!((o.net.as_str(), o.filters.as_slice()), ("virtio", std::slice::from_ref(&sp.filter)));
        let plain = gate_boot(&format!("ktest-{}", sp.name), &[&sp.filter], "virtio", &[], &[]);
        assert!(!plain.build.release && plain.config.is_empty() && plain.filters == o.filters);
    }
}

/// The quiet phase's join: part B's plan takes the open load rows of the tree's plan/KNOWN-REDS.md
/// (`reds::open_load_tests`) as its alone set, and each of their ktests gets an alone boot of its own in the plain and
/// in the release step.
#[test]
fn part_bs_plan_runs_the_open_load_rows_alone() {
    let root = std::env::temp_dir().join(format!("xt-partb-quiet-{}", std::process::id()));
    crate::util::unstick(&root);
    crate::reds::tests::write_quiet_table(&root);
    let mut gate = Gate::new(&root, None, None, Instant::now());
    let p = plan(&mut gate);
    let alone: Vec<String> = p.plan.alone.iter().map(|t| t.to_string()).collect();
    assert_eq!(alone, crate::reds::tests::QUIET);
    for step in ["ktest", "ktest release"] {
        let own: Vec<_> = (0..p.steps_of.len()).filter(|&g| p.steps_of[g] == step && p.plan.groups[g].alone).collect();
        assert_eq!(own.len(), 1, "{step}");
        assert!(p.plan.groups[own[0]].opts.filters.iter().any(|f| f.contains("mm.migrate.waiter_first")), "{step}: {:?}", p.plan.groups[own[0]].opts.filters);
    }
    crate::util::unstick(&root);
}

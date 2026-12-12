//! `cargo xtask tests list`: the register as a table on stdout and as JSON lines in `<target>/xtask/register.jsonl`
//! (a field without a value is left out), and the counts the reports compare with what a gate ran.
use super::id::{Kind, TestId};
use super::register::{Entry, Register, runs_text};
use super::json::Obj;
use std::collections::BTreeMap;
use std::path::Path;

pub fn json_line(e: &Entry) -> String {
    Obj::default()
        .s("id", Some(&e.id.to_string()))
        .s("kind", Some(e.id.kind().word()))
        .s("area", Some(&e.area))
        .s("owner", e.owner.as_ref().ok().map(String::as_str))
        .s("owner_problem", e.owner.as_ref().err().map(String::as_str))
        .list("runs", e.runs.iter().map(|r| r.word()))
        .s("no_run", e.no_run.as_deref())
        .n("vcpus", e.vcpus.map(f64::from))
        .s("mem", e.mem.as_deref())
        .b("judges_time", e.judges_time)
        .s("proves", e.proves.as_deref())
        .s("detail", Some(&e.detail))
        .s("source", e.source.as_deref())
        .list("problems", e.problems.iter().map(String::as_str))
        .line()
}

pub fn table_line(e: &Entry) -> String {
    let owner = e.owner.as_deref().unwrap_or("-");
    let res = match (&e.vcpus, &e.mem) {
        (None, None) => "-".to_string(),
        (v, m) => format!("{}/{}", v.map_or("?".into(), |v| v.to_string()), m.as_deref().unwrap_or("?")),
    };
    let time = if e.judges_time { " judges-time" } else { "" };
    let proves = e.proves.as_deref().unwrap_or("(no proves line)");
    format!("{:<38} {:<5} {:<8} {}{time}  {} | {proves}", runs_text(&e.runs), owner, res, e.id, e.detail)
}

/// The counts: per kind, host tests per step, ktests per class and run, scenarios per run.
pub fn counts(reg: &Register) -> Vec<String> {
    let mut lines = Vec::new();
    let of = |k: Kind| reg.entries.iter().filter(move |e| e.id.kind() == k);
    let tally = |it: &mut dyn Iterator<Item = String>| {
        let mut m: BTreeMap<String, usize> = BTreeMap::new();
        for k in it {
            *m.entry(k).or_default() += 1;
        }
        m.iter().map(|(k, n)| format!("{k} {n}")).collect::<Vec<_>>().join(", ")
    };
    let all: Vec<String> = Kind::ALL.iter().map(|k| format!("{} {}", k.word(), of(*k).count())).collect();
    lines.push(format!("register: {} tests: {}; {} helper script(s)", reg.entries.len(), all.join(", "), reg.helpers.len()));
    let listed: Vec<String> = reg.listed.iter().map(|(s, n)| format!("{s} {n}")).collect();
    lines.push(format!("register: host tests each step lists: {} (a test two steps run is one row)", listed.join(", ")));
    let doc = of(Kind::Host).filter(|e| matches!(&e.id, TestId::Host { target, .. } if target.starts_with("doc:"))).count();
    let ignored = of(Kind::Host).filter(|e| e.detail.contains("#[ignore]")).count();
    lines.push(format!("register: host tests: {doc} doc tests, {ignored} #[ignore] (run by the scenarios that feed them)"));
    let class = |e: &Entry| e.detail.split(" under").next().unwrap_or("").split('(').next().unwrap_or("").to_string();
    lines.push(format!("register: ktests per class: {}", tally(&mut of(Kind::Ktest).map(class))));
    for k in [Kind::Ktest, Kind::Scenario] {
        lines.push(format!("register: {}s per run: {}", k.word(), tally(&mut of(k).map(|e| runs_text(&e.runs)))));
    }
    let owners = tally(&mut reg.entries.iter().filter_map(|e| e.owner.as_ref().err()).map(|_| "no owner".to_string()));
    if !owners.is_empty() {
        let areas: std::collections::BTreeSet<&str> = reg.entries.iter().filter(|e| e.owner.is_err()).map(|e| e.area.as_str()).collect();
        lines.push(format!("register: {owners} (areas in no row of the owner table: {})", areas.into_iter().collect::<Vec<_>>().join(", ")));
    }
    if !reg.uncovered.is_empty() {
        let v: Vec<String> = reg.uncovered.iter().map(|(n, _, c)| format!("{n} ({c})")).collect();
        lines.push(format!("register: packages with #[test] lines that no gate step runs ({}): {}", v.len(), v.join(", ")));
    }
    lines
}

/// Writes the JSON lines; returns the file.
pub fn write_json(root: &Path, reg: &Register) -> Result<std::path::PathBuf, String> {
    let file = crate::util::xdir(root).join("register.jsonl");
    let mut s = String::new();
    for e in &reg.entries {
        s.push_str(&json_line(e));
    }
    for (n, d, c) in &reg.uncovered {
        let folder = d.display().to_string();
        s.push_str(&Obj::default().s("package", Some(n)).s("folder", Some(&folder)).n("test_lines", Some(*c as f64)).list("runs", []).line());
    }
    std::fs::create_dir_all(crate::util::xdir(root)).and_then(|()| std::fs::write(&file, s)).map_err(|e| format!("register: {}: {e}", file.display()))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi_diff::Json;
    use crate::testreg::runs::FixedRun;

    /// A register row reads back as JSON: its lists, its flag, and no field for a value it does not have.
    #[test]
    fn a_register_row_reads_back() {
        let e = Entry {
            id: TestId::Ktest("mm.alloc.page".into()),
            area: "mm".into(),
            owner: Err("no row for \"mm\"".into()),
            runs: vec![FixedRun::Gate, FixedRun::Fullrun],
            no_run: None,
            vcpus: Some(2),
            mem: Some("2G".into()),
            judges_time: false,
            proves: None,
            detail: "Safe".into(),
            source: Some("crates/mm/src/a.rs:3".into()),
            problems: vec!["registered twice".into()],
        };
        let j = Json::parse(json_line(&e).trim_end()).unwrap();
        let s = |k: &str| j.get(k).and_then(Json::as_str);
        assert_eq!((s("id"), s("kind"), s("owner"), s("owner_problem")), (Some("ktest:mm.alloc.page"), Some("ktest"), None, Some("no row for \"mm\"")));
        assert_eq!((j.get("vcpus"), j.get("judges_time"), j.get("proves")), (Some(&Json::Num(2.0)), Some(&Json::Bool(false)), None));
        let words = |k: &str| match j.get(k) {
            Some(Json::Arr(v)) => v.iter().map(|x| x.as_str().unwrap().to_string()).collect::<Vec<_>>(),
            other => panic!("{k}: {other:?}"),
        };
        assert_eq!((words("runs"), words("problems")), (vec!["gate".to_string(), "fullrun".into()], vec!["registered twice".to_string()]));
    }

    /// A doc test counts by its target, never by a module that is called `doc`.
    #[test]
    fn doc_tests_count_by_their_target() {
        let host = |s: &str| {
            let mut e = Entry::new(TestId::parse(s).unwrap(), "a");
            e.runs = vec![FixedRun::Gate];
            e
        };
        let reg = Register { entries: vec![host("host:a::doc:src/lib.rs::(line 3)"), host("host:xtask::src/main.rs::testreg::doc::tests::t")], ..Register::default() };
        assert!(counts(&reg).iter().any(|l| l == "register: host tests: 1 doc tests, 0 #[ignore] (run by the scenarios that feed them)"), "{:?}", counts(&reg));
    }
}

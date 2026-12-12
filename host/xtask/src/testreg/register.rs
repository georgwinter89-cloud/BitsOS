//! The register: every test of the tree, generated from the sources and the gate's own listings, never edited by
//! hand. Per test its kind, area, owner lane, fixed runs, resource needs and proves line.
use super::id::TestId;
use super::marks::{self, Marks};
use super::owner::{ktest_area, owner};
use super::runs::{FixedRun, class_runs};
use super::{scan_host, scan_ktest};
use crate::suite::host_steps::{FULLRUN_STEPS, GATE_STEPS, SCRIPT_STEPS, gate_boot_named};
use crate::util::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: TestId,
    pub area: String,
    pub owner: Result<String, String>,
    pub runs: Vec<FixedRun>,
    /// Why a test has no fixed run.
    pub no_run: Option<String>,
    pub vcpus: Option<u32>,
    pub mem: Option<String>,
    pub judges_time: bool,
    pub proves: Option<String>,
    /// The class of a ktest, the steps of a host test, a script's run mark.
    pub detail: String,
    pub source: Option<String>,
    /// What the register finds wrong with the test's own lines (a run mark against the derived run, a mark that
    /// does not read, a name twice): red in the lint.
    pub problems: Vec<String>,
}

impl Entry {
    pub(super) fn new(id: TestId, area: &str) -> Entry {
        Entry {
            id,
            area: area.to_string(),
            owner: owner(area),
            runs: vec![],
            no_run: None,
            vcpus: None,
            mem: None,
            judges_time: false,
            proves: None,
            detail: String::new(),
            source: None,
            problems: vec![],
        }
    }
}

#[derive(Debug, Default)]
pub struct Register {
    pub entries: Vec<Entry>,
    /// `# helper` scripts: not tests.
    pub helpers: Vec<String>,
    /// Packages with `#[test]` lines that no gate step runs: (name, folder, how many lines).
    pub uncovered: Vec<(String, PathBuf, usize)>,
    /// How many tests each `cargo test` step lists (a test two steps run counts in both; the register has it once).
    pub listed: Vec<(&'static str, usize)>,
    /// Listed tests the register could not name: red in the lint.
    pub lost: Vec<String>,
}

fn source_of(root: &Path, f: &Path, line: usize) -> String {
    format!("{}:{line}", f.strip_prefix(root).unwrap_or(f).display())
}

/// The ktests: their class's runs, the scenario a `Run` names, the plain boot's resources otherwise.
fn ktests(root: &Path, scripts: &BTreeMap<String, Marks>) -> Result<Vec<Entry>, String> {
    let plain = crate::qemu::QemuOpts::new("ktest");
    let mut out: Vec<Entry> = Vec::new();
    for f in scan_ktest::scan(root)? {
        let off: Vec<String> = f.off_cfgs().into_iter().map(String::from).collect();
        let mut e = Entry::new(TestId::Ktest(f.name.clone()), ktest_area(&f.name));
        (e.proves, e.judges_time, e.detail) = (f.proves, f.judges_time, f.class.clone());
        e.source = Some(source_of(root, &f.file, f.line));
        (e.vcpus, e.mem) = (Some(plain.smp), Some(plain.mem.clone()));
        if !crate::stable::is_ktest_name(&f.name) {
            e.problems.push(format!("{:?} is no ktest name (dotted lower-case words)", f.name));
        }
        match class_runs(&f.class) {
            _ if !off.is_empty() => {
                e.detail.push_str(&format!(" under {}", off.join(" ")));
                e.no_run = Some(format!("the ktest kernel is not built with {}: no boot has it", off[0]));
            }
            Ok(cr) => {
                e.runs = cr.runs;
                match cr.named {
                    Some(n) if n.starts_with("gate/") && !gate_boot_named(&n) => {
                        e.runs.retain(|r| *r != FixedRun::Gate);
                        e.no_run = Some(format!("its class names the boot {n}, which the gate's table (suite/host_steps.rs GATE_BOOTS) does not have"));
                    }
                    Some(n) if n.starts_with("gate/") => {}
                    Some(n) => match scripts.get(&n) {
                        Some(m) if m.minipc => {
                            e.runs.retain(|r| *r != FixedRun::Gate);
                            e.no_run = Some(format!("its class names host/tests/{n}.sh, which carries `# minipc:`"));
                        }
                        Some(m) => (e.vcpus, e.mem) = (m.vcpus, m.mem.clone()),
                        None => {
                            e.runs.retain(|r| *r != FixedRun::Gate);
                            e.no_run = Some(format!("its class names host/tests/{n}.sh, which does not exist"));
                        }
                    },
                    None => {}
                }
            }
            Err(why) => e.no_run = Some(why),
        }
        if let Some(prev) = out.last().filter(|p| p.id == e.id) {
            let at = prev.source.clone().unwrap_or_default();
            e.problems.push(format!("registered twice (also at {at})"));
        }
        out.push(e);
    }
    Ok(out)
}

/// Every scenario script with its marks, `<folder>/<script>` -> marks (helpers included).
fn script_marks(root: &Path) -> Result<BTreeMap<String, Marks>, String> {
    let mut m = BTreeMap::new();
    for d in list_dir(&root.join("host/tests"))?.into_iter().filter(|e| e.path().is_dir()) {
        let folder = d.file_name().to_string_lossy().to_string();
        for p in list_dir(&d.path())?.into_iter().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "sh")) {
            let text = std::fs::read_to_string(&p).map_err(|e| format!("register: {}: {e}", p.display()))?;
            let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
            m.insert(format!("{folder}/{stem}"), marks::parse(&text));
        }
    }
    Ok(m)
}

fn scenarios(scripts: &BTreeMap<String, Marks>, named: &BTreeSet<String>, reg: &mut Register) {
    for (name, m) in scripts {
        let (folder, script) = name.split_once('/').expect("folder/script");
        if m.helper {
            reg.helpers.push(name.clone());
            continue;
        }
        let mut e = Entry::new(TestId::Scenario { folder: folder.into(), script: script.into() }, folder);
        (e.proves, e.judges_time, e.vcpus, e.mem) = (m.proves.clone(), m.judges_time, m.vcpus, m.mem.clone());
        e.source = Some(format!("host/tests/{name}.sh"));
        e.problems.extend(m.bad.iter().cloned());
        if folder == "minipc" {
            e.runs = vec![match script {
                "desktop" => FixedRun::MinipcDesktop,
                "bare" => FixedRun::MinipcBare,
                _ => FixedRun::MinipcHand,
            }];
        } else if m.minipc {
            e.no_run = Some("carries `# minipc:`: no run starts it, its checks run where the mark says".into());
        } else {
            let in_gate = named.contains(name) || crate::suite::ALWAYS_IN_GATE.contains(&name.as_str());
            let as_step = SCRIPT_STEPS.iter().find(|st| st.scenario() == Some(name.as_str())).map(|st| st.name);
            e.runs = match (in_gate, as_step) {
                (true, _) => vec![FixedRun::Gate],
                (false, Some(st)) => {
                    e.detail = format!("gate step {st}");
                    vec![FixedRun::Gate, FixedRun::Fullrun]
                }
                (false, None) => vec![FixedRun::Fullrun],
            };
            e.problems.extend(resource_problems(m));
        }
        if let Some(r) = &m.run {
            match FixedRun::from_word(r) {
                Some(w) if e.runs.contains(&w) => {}
                Some(_) => e.problems.push(format!("its mark says `# run: {r}`, the register derives {}", runs_text(&e.runs))),
                None => e.problems.push(format!("`# run: {r}` is no fixed run ({})", FixedRun::ALL.map(FixedRun::word).join(", "))),
            }
        }
        reg.entries.push(e);
    }
}

/// A script part B and fullrun plan (crate::suite::jobs::script_job) says what its guests need: both marks, and `0`
/// for both or for neither (a script with no guest has neither vCPUs nor memory).
fn resource_problems(m: &Marks) -> Vec<String> {
    let mut v = Vec::new();
    for (mark, missing) in [("# vcpus:", m.vcpus.is_none()), ("# mem:", m.mem.is_none())] {
        if missing {
            v.push(format!("no `{mark}` mark: part B and fullrun plan a script by its `# vcpus:` and `# mem:`"));
        }
    }
    if let (Some(c), Some(mem)) = (m.vcpus, m.mem.as_deref()) {
        if (c == 0) != (mem == "0") {
            v.push(format!("`# vcpus: {c}` and `# mem: {mem}` disagree: 0 for both (no guest) or for neither"));
        }
    }
    v
}

pub fn runs_text(r: &[FixedRun]) -> String {
    if r.is_empty() { "none".into() } else { r.iter().map(|x| x.word()).collect::<Vec<_>>().join(",") }
}

/// The scenarios that feed an ignored host test: a script that names its function, or that names a file of its
/// folder that names it.
pub(crate) fn feeders(root: &Path, leaf: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for d in list_dir(&root.join("host/tests"))?.into_iter().filter(|e| e.path().is_dir()) {
        let folder = d.file_name().to_string_lossy().to_string();
        let files: Vec<(PathBuf, String)> = list_dir(&d.path())?
            .into_iter()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .filter_map(|p| report(std::fs::read_to_string(&p), || format!("register: {}", p.display())).map(|t| (p, t)))
            .collect();
        let naming: Vec<&PathBuf> = files.iter().filter(|(_, t)| t.contains(leaf)).map(|(p, _)| p).collect();
        for (p, t) in files.iter().filter(|(p, _)| p.extension().is_some_and(|x| x == "sh")) {
            let via_helper = naming.iter().any(|h| h.extension().is_none_or(|x| x != "sh") && h.file_name().is_some_and(|n| t.contains(&*n.to_string_lossy())));
            if naming.contains(&p) || via_helper {
                out.push(format!("{folder}/{}", p.file_stem().unwrap_or_default().to_string_lossy()));
            }
        }
    }
    Ok(out)
}

fn host_tests(root: &Path, reg: &mut Register) -> Result<(), String> {
    let mut by_id: BTreeMap<TestId, Entry> = BTreeMap::new();
    let scen: BTreeMap<String, Vec<FixedRun>> = reg.entries.iter().filter_map(|e| match &e.id {
        TestId::Scenario { folder, script } => Some((format!("{folder}/{script}"), e.runs.clone())),
        _ => None,
    }).collect();
    let listing = scan_host::scan(root)?;
    reg.lost = listing.lost;
    let tests = listing.tests;
    for hs in crate::suite::host_steps::HOST_STEPS {
        reg.listed.push((hs.name, tests.iter().filter(|t| t.step == hs.name).count()));
    }
    for t in tests {
        if let Some(e) = by_id.get_mut(&t.id) {
            e.detail.push_str(&format!(", {}", t.step));
            continue;
        }
        let TestId::Host { krate, path, .. } = &t.id else { continue };
        let mut e = Entry::new(t.id.clone(), krate);
        (e.proves, e.judges_time, e.detail) = (t.proves.clone(), t.judges_time, format!("step {}", t.step));
        e.source = t.source.as_ref().map(|(f, l)| source_of(root, f, *l));
        match &t.ignored {
            None => e.runs = vec![FixedRun::Gate],
            Some(msg) => {
                let leaf = path.rsplit("::").next().unwrap_or(path);
                let fed = feeders(root, leaf)?;
                let mut runs: Vec<FixedRun> = fed.iter().flat_map(|s| scen.get(s).cloned().unwrap_or_default()).collect();
                runs.sort();
                runs.dedup();
                e.detail.push_str(&format!(", #[ignore]{}, fed by {}", if msg.is_empty() { String::new() } else { format!(" {msg:?}") }, if fed.is_empty() { "no scenario".into() } else { fed.join(" ") }));
                if runs.is_empty() {
                    e.no_run = Some("#[ignore] and no scenario of host/tests names it".into());
                }
                e.runs = runs;
            }
        }
        by_id.insert(t.id.clone(), e);
    }
    reg.entries.extend(by_id.into_values());
    reg.uncovered = scan_host::uncovered(root)?;
    Ok(())
}

fn steps(reg: &mut Register) {
    for (list, run) in [(GATE_STEPS, FixedRun::Gate), (FULLRUN_STEPS, FixedRun::Fullrun)] {
        for s in list {
            let mut e = Entry::new(TestId::Step(s.name.to_string()), "desk");
            (e.runs, e.proves) = (vec![run], Some(s.proves.to_string()));
            e.detail = if s.always { "never left out".into() } else { String::new() };
            reg.entries.push(e);
        }
    }
}

/// The scenario scripts these ktest classes name (`Run("<folder>/<script>")`), the gate's own boots (`gate/`) left
/// out: the register puts them in the gate, and the gate's part B runs them (suite/part_b.rs).
pub fn named_scripts<'a>(classes: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    classes.into_iter().filter_map(|c| class_runs(c).ok()?.named).filter(|n| !n.starts_with("gate/")).collect()
}

/// What the sources alone give: the ktests, the scenarios and the steps (no build).
pub fn from_sources(root: &Path) -> Result<Register, String> {
    let scripts = script_marks(root)?;
    let mut reg = Register::default();
    let kt = ktests(root, &scripts)?;
    let named = named_scripts(kt.iter().map(|e| e.detail.as_str()));
    reg.entries.extend(kt);
    scenarios(&scripts, &named, &mut reg);
    steps(&mut reg);
    Ok(reg)
}

/// The register of the tree at `root`: the sources' tests and the host tests the gate's steps list (which builds
/// their binaries).
pub fn build(root: &Path) -> Result<Register, String> {
    let mut reg = from_sources(root)?;
    host_tests(root, &mut reg)?;
    Ok(reg)
}

#[cfg(test)]
#[path = "register_tests.rs"]
mod tests;

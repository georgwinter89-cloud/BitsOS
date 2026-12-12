//! What a scenario script (and what it sources) says about the tests and programs it uses, read from its text: its
//! ktest filters (`ktest=nw.virtio,contract.netdevice`, `TESTS="..."`, `KTEST ok fs.x`), the packages and programs
//! it names in a command's place (`-p bitspkg`, `/bin/settings`, `cargo xtask`) or as the start of a log line it
//! waits for (`"bitsmcp: serving`), and the repo files it reads.
use crate::affected::literals::{log_names, names_after, repo_path, sh_words};
use crate::suite::Script;
use std::collections::BTreeSet;
use std::path::Path;

/// How deep `. lib.bash` is followed, as the sysroot check does.
const SOURCE_DEPTH: u32 = 3;

/// The shapes in which a script names a package or a program.
const COMMAND_SHAPES: &[&str] = &["-p ", "--package ", "--bin ", "cargo ", "bin/"];

#[derive(Debug, Default)]
pub struct ScriptInfo {
    /// `<folder>/<script>`.
    pub run: String,
    pub folder: String,
    /// The script and the files it sources, repo-relative.
    pub files: Vec<String>,
    filters: Vec<Filter>,
    /// A `ktest=$var`: when the text spells no test at all, any affected ktest counts.
    unresolved: bool,
    /// Words in a command's place; matched against package and program names.
    pub names: BTreeSet<String>,
    /// Repo paths the text names.
    pub paths: BTreeSet<String>,
    /// The text of the script and what it sources.
    pub text: String,
}

/// One comma list of filter terms, read as the kernel's `ktest::matches`: a name is in when it starts with a wanted
/// term (or nothing is wanted) and with no `-` term.
#[derive(Debug, Default, PartialEq, Eq)]
struct Filter {
    want: Vec<String>,
    out: Vec<String>,
}

impl Filter {
    fn selects(&self, name: &str) -> bool {
        (self.want.is_empty() || self.want.iter().any(|w| name.starts_with(w.as_str()))) && !self.out.iter().any(|o| name.starts_with(o.as_str()))
    }
}

/// The registered names a reader of filters needs: every name (sorted), and their first words (`nw`, `contract`).
pub struct Names<'a> {
    pub all: &'a BTreeSet<String>,
    pub heads: BTreeSet<&'a str>,
}

impl<'a> Names<'a> {
    pub fn new(all: &'a BTreeSet<String>) -> Names<'a> {
        Names { all, heads: all.iter().filter_map(|n| n.split('.').next()).collect() }
    }

    fn starts_one(&self, term: &str) -> bool {
        self.all.range(term.to_string()..).next().is_some_and(|n| n.starts_with(term))
    }

    /// A word as a filter term: a dotted prefix of a registered name whose first word is a test area, or, on a
    /// `ktest=` or `xtask ktest` line, a bare area (`ktest=rb,-rb.crash.x`).
    fn term(&self, w: &str, ktest_line: bool) -> Option<String> {
        let w = w.split('$').next().unwrap_or("").trim_end_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_'));
        let ok = !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.');
        let head = w.split('.').next().unwrap_or("");
        let dotted = w.contains('.') && self.heads.contains(head);
        (ok && (dotted || (ktest_line && self.heads.contains(w))) && self.starts_one(w)).then(|| w.to_string())
    }
}

/// Reads one script and what it sources. A script that cannot be read is an error (its tests would go missing); a
/// sourced file that is not there names nothing, as for the sysroot check.
pub fn read(root: &Path, s: &Script, names: &Names, files: &[String]) -> Result<ScriptInfo, String> {
    let mut info = ScriptInfo { run: format!("{}/{}", s.lane, s.name), folder: s.lane.clone(), ..Default::default() };
    let text = std::fs::read_to_string(&s.path).map_err(|e| format!("affected: cannot read {}: {e}", s.path.display()))?;
    let mut todo = vec![(s.path.clone(), text, SOURCE_DEPTH)];
    let mut seen = BTreeSet::new();
    while let Some((path, text, depth)) = todo.pop() {
        let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().to_string();
        if !seen.insert(rel.clone()) {
            continue;
        }
        info.files.push(rel);
        take(&mut info, &text, names, files);
        info.text.push_str(&text);
        for l in text.lines().filter(|_| depth > 0) {
            if let Some(p) = crate::sysroot_need::sourced(root, &path, l) {
                let what = || format!("affected: cannot read {}, sourced by {}", p.display(), path.display());
                if let Some(t) = crate::util::absent(std::fs::read_to_string(&p)).map_err(|e| format!("{}: {e}", what()))? {
                    todo.push((p, t, depth - 1));
                }
            }
        }
    }
    Ok(info)
}

fn take(info: &mut ScriptInfo, text: &str, names: &Names, files: &[String]) {
    for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
        let line = line.replace('\\', "");
        let ktest_line = line.contains("ktest=") || line.contains("xtask ktest ");
        info.unresolved |= line.contains("ktest=$");
        if ktest_bare(&line) {
            info.filters.push(Filter::default());
        }
        for w in sh_words(&line) {
            let mut f = Filter::default();
            for part in w.split(',') {
                match part.strip_prefix('-') {
                    Some(o) => f.out.extend(names.term(o, ktest_line)),
                    None => f.want.extend(names.term(part, ktest_line)),
                }
            }
            // A list of only `-` terms read from a word is not a filter of its own: `-p`, `--x` are options.
            if !f.want.is_empty() {
                info.filters.push(f);
            }
            info.paths.extend(repo_path(w, files));
        }
        for shape in COMMAND_SHAPES {
            info.names.extend(names_after(&line, shape).into_iter().map(String::from));
        }
        info.names.extend(log_names(&line).into_iter().map(String::from));
    }
}

/// `cargo xtask ktest` with no filter: every test (an empty filter).
fn ktest_bare(line: &str) -> bool {
    line.split_once("xtask ktest").is_some_and(|(_, r)| r.trim().is_empty() || r.trim_start().starts_with("--"))
}

impl ScriptInfo {
    /// Whether the script's filters select one of `affected` (sorted names).
    pub fn selects_any(&self, affected: &BTreeSet<&str>) -> bool {
        (self.unresolved && self.filters.is_empty() && !affected.is_empty()) || self.filters.iter().any(|f| affected.iter().any(|n| f.selects(n)))
    }
}

//! The ktests of the tree from their sources: every `ktest!("name", Class, f)` call, and the calls of a local macro
//! that makes one (`bb_case!(fn, "case", "ul.bb.case")`), with the first line of the test function's doc comment as
//! its proves line. A test whose function a macro makes says it in a `// proves: <line>` right above the call.
use super::doc::{doc_first, fn_name};
use crate::util::list_dir_if_there;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    /// As the source writes it: `Safe`, `Run("nv/10-nvme")`.
    pub class: String,
    pub file: PathBuf,
    pub line: usize,
    pub proves: Option<String>,
    /// A doc line `Judges time: <why>`: the test judges a wall-clock bound.
    pub judges_time: bool,
    /// The `#[cfg(...)]` attributes on the call and on the module declarations that lead to its file.
    pub cfgs: Vec<String>,
}

/// The cfgs a ktest kernel is built with (`xtask build --ktest`; its `ktest` feature turns on the crates' `lockstat`,
/// RV-15): a test under any other is in no boot.
pub const KTEST_KERNEL_CFGS: &[&str] = &["#[cfg(not(test))]", "#[cfg(target_os = \"none\")]", "#[cfg(not(bitsos_no_ktests))]", "#[cfg(feature = \"ktest\")]", "#[cfg(feature = \"lockstat\")]"];

impl Found {
    /// The test's cfgs a ktest kernel is not built with (`KTEST_KERNEL_CFGS`): none means some boot has the test.
    pub fn off_cfgs(&self) -> Vec<&str> {
        self.cfgs.iter().map(String::as_str).filter(|c| !KTEST_KERNEL_CFGS.contains(c)).collect()
    }
}

/// The `#[cfg(...)]` lines right above line `at` (0-based).
fn cfgs_above(lines: &[&str], at: usize) -> Vec<String> {
    let mut v = Vec::new();
    let mut i = at;
    while i > 0 {
        i -= 1;
        let t = lines[i].trim();
        if !t.starts_with("#[") {
            break;
        }
        if t.starts_with("#[cfg(") {
            v.push(t.to_string());
        }
    }
    v
}

/// The `#[cfg(...)]` attributes on the `mod` declarations from the crate root down to `file`.
pub fn module_cfgs(file: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = file.to_path_buf();
    loop {
        let stem = cur.file_stem().unwrap_or_default().to_string_lossy().to_string();
        let dir = cur.parent().unwrap_or(Path::new("")).to_path_buf();
        if matches!(stem.as_str(), "lib" | "main") || dir.file_name().is_some_and(|d| d == "src") && stem == "mod" {
            return Ok(out);
        }
        // `a/b.rs` is declared in `a.rs`, `a/mod.rs`, `a/lib.rs` or `a/main.rs`; `a/b/mod.rs` the same as `a/b.rs`.
        let (name, decl_dir) = if stem == "mod" { (dir.file_name().unwrap_or_default().to_string_lossy().to_string(), dir.parent().unwrap_or(Path::new("")).to_path_buf()) } else { (stem, dir) };
        let mut parents = vec![decl_dir.join("mod.rs"), decl_dir.join("lib.rs"), decl_dir.join("main.rs")];
        parents.extend(decl_dir.parent().map(|p| p.join(format!("{}.rs", decl_dir.file_name().unwrap_or_default().to_string_lossy()))));
        let mut found = None;
        for p in parents.into_iter().filter(|p| p.is_file()) {
            let text = std::fs::read_to_string(&p).map_err(|e| format!("ktests: {}: {e}", p.display()))?;
            let lines: Vec<&str> = text.lines().collect();
            let decl = lines.iter().position(|l| {
                let t = l.trim();
                let t = t.strip_prefix("pub(crate) ").or_else(|| t.strip_prefix("pub ")).unwrap_or(t);
                t == format!("mod {name};")
            });
            if let Some(at) = decl {
                out.extend(cfgs_above(&lines, at));
                found = Some(p);
                break;
            }
        }
        // A file no `mod` line names (a `#[path]` module, a build script's include): its own cfgs only.
        let Some(parent) = found else { return Ok(out) };
        cur = parent;
    }
}

/// Every `.rs` file below `dirs` (a folder that is not there has none; one that cannot be read is an error).
pub fn rs_files(dirs: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let mut todo = dirs.to_vec();
    while let Some(d) = todo.pop() {
        for e in list_dir_if_there(&d)?.unwrap_or_default() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The text from `open` (just after a `(`, `{` or `[`) to its closing bracket, string and char literals skipped.
fn balanced(s: &str, open: usize) -> Option<&str> {
    let b = s.as_bytes();
    let mut depth = 1;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' | b'{' | b'[' => depth += 1,
            b')' | b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[open..i]);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Top-level comma-separated arguments, trimmed.
fn args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut depth, mut start, mut in_str) = (0i32, 0, false);
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' if in_str => i += 1,
            b'"' => in_str = !in_str,
            b'(' | b'[' | b'{' if !in_str => depth += 1,
            b')' | b']' | b'}' if !in_str => depth -= 1,
            b',' if !in_str && depth == 0 => {
                out.push(s[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    let last = s[start..].trim();
    if !last.is_empty() {
        out.push(last.to_string());
    }
    out
}

fn literal(a: &str) -> Option<String> {
    a.strip_prefix('"')?.strip_suffix('"').map(String::from)
}

/// The places `<name>!(` is called in `text`, as (byte offset of its arguments, line number), outside line comments.
fn calls(text: &str, name: &str) -> Vec<(usize, usize)> {
    let pat = format!("{name}!(");
    let mut out = Vec::new();
    for (at, _) in text.match_indices(&pat) {
        let before = &text[..at];
        let prev = before.chars().next_back();
        // `ktest::ktest!(` is a call; `$crate::ktest!(`, `my_ktest!(` and `x.ktest!(` are not.
        let ok = match prev {
            None => true,
            Some(c) if c.is_alphanumeric() || c == '_' || c == '$' || c == '.' => false,
            Some(':') => before.ends_with("ktest::") && !before.ends_with("$crate::"),
            Some(_) => true,
        };
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        if ok && !text[line_start..at].trim_start().starts_with("//") {
            out.push((at + pat.len(), before.matches('\n').count() + 1));
        }
    }
    out
}

/// A local macro whose body calls `ktest!` with its own parameters: which of its arguments is the name and which
/// the function, and the class it gives.
struct Wrapper {
    name: String,
    name_arg: usize,
    fn_arg: Option<usize>,
    class: String,
}

fn wrappers(text: &str) -> Vec<Wrapper> {
    let mut out = Vec::new();
    for (at, _) in text.match_indices("macro_rules!") {
        let rest = &text[at + "macro_rules!".len()..];
        let name: String = rest.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        let Some(brace) = rest.find('{') else { continue };
        let Some(body) = balanced(rest, brace + 1) else { continue };
        let Some(open) = body.find('(') else { continue };
        let Some(matcher) = balanced(body, open + 1) else { continue };
        let params: Vec<String> = args(matcher).iter().map(|p| p.trim_start_matches('$').split(':').next().unwrap_or("").to_string()).collect();
        for (args_at, _) in calls(body, "ktest") {
            let Some(a) = balanced(body, args_at).map(args) else { continue };
            let pos = |a: Option<&String>| a.and_then(|v| v.strip_prefix('$')).and_then(|v| params.iter().position(|p| p == v));
            if let (Some(name_arg), Some(class)) = (pos(a.first()), a.get(1)) {
                out.push(Wrapper { name: name.clone(), name_arg, fn_arg: pos(a.get(2)), class: class.clone() });
            }
        }
    }
    out
}

/// The one line `fn <name>(` or `fn <name><` of the file (0-based), none when there is none or several.
fn fn_line(lines: &[&str], name: &str) -> Option<usize> {
    let mut hits = lines.iter().enumerate().filter(|(_, l)| fn_name(l) == Some(name));
    let first = hits.next()?.0;
    hits.next().is_none().then_some(first)
}

/// Every ktest one file registers.
pub fn scan_text(file: &Path, text: &str) -> Vec<Found> {
    scan_file(file, text).found
}

/// What one file registers, and whether it calls `ktest!` in a shape this reader does not follow.
pub struct FileScan {
    pub found: Vec<Found>,
    /// A call whose name is no literal outside a wrapper macro this reader follows, a call it cannot cut into
    /// arguments, or a wrapper never called in the file: the file's tests may be missing from `found`.
    pub unread: bool,
}

/// `scan_text`, with the calls it could not read told apart (`FileScan::unread`). `ktest!(@..` is the ktest macro's
/// own inner arm, no registration.
pub fn scan_file(file: &Path, text: &str) -> FileScan {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut unread = false;
    let mut params = 0;
    let mut add = |name: String, class: String, func: Option<&String>, line: usize| {
        let by_comment = line.checked_sub(2).and_then(|i| lines.get(i)).and_then(|l| l.trim().strip_prefix("// proves:")).map(|p| p.trim().to_string());
        let leaf = func.map(|f| f.rsplit("::").next().unwrap_or(f).to_string());
        let (doc, judges_time) = leaf.and_then(|f| fn_line(&lines, &f)).map_or((None, false), |l| doc_first(&lines, l, false));
        let cfgs = cfgs_above(&lines, line - 1);
        out.push(Found { name, class, file: file.to_path_buf(), line, proves: by_comment.filter(|p| !p.is_empty()).or(doc), judges_time, cfgs });
    };
    for (at, line) in calls(text, "ktest") {
        let Some(a) = balanced(text, at).map(args) else {
            unread = true;
            continue;
        };
        match (a.first().and_then(|n| literal(n)), a.first(), a.get(1)) {
            (Some(name), _, Some(class)) => add(name, class.clone(), a.get(2), line),
            (None, Some(n), _) if n.starts_with('@') => {}
            (None, Some(n), _) if n.starts_with('$') => params += 1,
            _ => unread = true,
        }
    }
    let wrappers = wrappers(text);
    // Each `ktest!($..)` stands in a macro's body; one this reader did not take as a wrapper hides its tests.
    unread |= params > wrappers.len();
    for w in wrappers {
        let invoked = calls(text, &w.name);
        unread |= invoked.is_empty();
        for (at, line) in invoked {
            match balanced(text, at).map(args).and_then(|a| a.get(w.name_arg).and_then(|n| literal(n)).map(|n| (n, a))) {
                Some((name, a)) => add(name, w.class.clone(), w.fn_arg.and_then(|i| a.get(i)), line),
                None => unread = true,
            }
        }
    }
    FileScan { found: out, unread }
}

/// Every ktest of the tree (crates/ and kernel/), in name order.
pub fn scan(root: &Path) -> Result<Vec<Found>, String> {
    let mut out = Vec::new();
    for f in rs_files(&[root.join("crates"), root.join("kernel")])? {
        let text = std::fs::read_to_string(&f).map_err(|e| format!("ktests: {}: {e}", f.display()))?;
        if text.contains("ktest!(") || text.contains("macro_rules!") {
            let found = scan_text(&f, &text);
            if !found.is_empty() {
                let m = module_cfgs(&f)?;
                out.extend(found.into_iter().map(|mut t| {
                    t.cfgs.extend(m.iter().cloned());
                    t
                }));
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"
/// Allocates a page.
///
/// Judges time: the bound is the hypervisor's.
#[cfg(test)]
fn alloc_page() -> TestResult { Ok(()) }
ktest!("mm.alloc.page", Safe, alloc_page);
ktest::ktest!(
    "nv.boot.reload",
    Run("nv/10-nvme"),
    tests::reload
);
mod tests {
    // A line comment is no doc.
    pub fn reload() -> TestResult { Ok(()) }
}
// ktest!("not.a.test", Safe, nothing);
/// `ktest::ktest!("doc.example", Safe, f);`
fn helper() {}
ktest!("hw.port", RunHw("a/b"), helper);
macro_rules! case {
    ($fn:ident, $name:literal, $test:literal) => {
        fn $fn() -> TestResult { run($name) }
        ktest!($test, Safe, $fn);
    };
}
// proves: the pipeline case matches CachyOS's transcript
case!(pipeline, "pipeline", "ul.bb.pipeline");
case!(files, "files", "ul.bb.files");
"#;

    /// Every call form, a wrapper macro's calls, the class and the doc line are found.
    #[test]
    fn calls_wrappers_classes_and_doc_lines_are_found() {
        let f = scan_text(Path::new("x.rs"), SRC);
        let by = |n: &str| f.iter().find(|t| t.name == n).unwrap_or_else(|| panic!("{n} in {f:?}"));
        assert_eq!(f.len(), 5, "{f:?}");
        let a = by("mm.alloc.page");
        assert_eq!((a.class.as_str(), a.proves.as_deref(), a.judges_time, a.line), ("Safe", Some("Allocates a page."), true, 7));
        let b = by("nv.boot.reload");
        assert_eq!((b.class.as_str(), b.proves.as_deref()), ("Run(\"nv/10-nvme\")", None));
        assert_eq!(by("hw.port").proves.as_deref(), Some("`ktest::ktest!(\"doc.example\", Safe, f);`"));
        assert_eq!(by("ul.bb.pipeline").proves.as_deref(), Some("the pipeline case matches CachyOS's transcript"));
        assert_eq!((by("ul.bb.files").class.as_str(), by("ul.bb.files").proves.as_deref()), ("Safe", None));
        assert!(!f.iter().any(|t| t.name.contains("not.a") || t.name.contains("doc.example")));
    }

    /// A file's calls this reader does not follow are told: a name that is no literal, a wrapper whose name parameter
    /// it cannot see, a wrapper never called; the ktest macro's own inner arm and the known forms are not.
    #[test]
    fn calls_the_reader_does_not_follow_are_unread() {
        let unread = |t: &str| scan_file(Path::new("x.rs"), t).unread;
        assert!(!unread(SRC));
        assert!(!unread("ktest!(@entry $name, Safe, $func);\n"));
        assert!(unread("const N: &str = \"a.b\";\nktest!(N, Safe, f);\n"));
        assert!(unread("macro_rules! m {\n    ($n:literal) => { ktest!($other, Safe, f); };\n}\nm!(\"a.b\");\n"));
        assert!(unread("macro_rules! m {\n    ($n:literal) => { ktest!($n, Safe, f); };\n}\n"));
        assert!(!unread("macro_rules! m {\n    ($n:literal) => { ktest!($n, Safe, f); };\n}\nm!(\"a.b\");\n"));
    }

    /// A module a cfg leaves out of the ktest kernel carries its cfg to its tests, through every level.
    #[test]
    fn the_cfgs_of_the_module_chain_are_found() {
        let root = std::env::temp_dir().join(format!("xt-scankt-cfg-{}", std::process::id()));
        crate::util::unstick(&root);
        let put = |p: &str, t: &str| {
            std::fs::create_dir_all(root.join(p).parent().unwrap()).unwrap();
            std::fs::write(root.join(p), t).unwrap();
        };
        put("crates/a/src/lib.rs", "mod plain;
#[cfg(bitsos_fd_measure)]
#[allow(dead_code)]
mod measure;
");
        put("crates/a/src/plain.rs", "ktest!(\"a.plain\", Safe, f);
#[cfg(not(test))]
ktest!(\"a.kernel\", Safe, f);
");
        put("crates/a/src/measure/mod.rs", "pub(crate) mod deep;
");
        put("crates/a/src/measure/deep.rs", "ktest!(\"a.deep\", Safe, f);
");
        let t = scan(&root).unwrap();
        let cfgs = |n: &str| t.iter().find(|x| x.name == n).unwrap().cfgs.clone();
        assert!(cfgs("a.plain").is_empty());
        assert_eq!(cfgs("a.kernel"), ["#[cfg(not(test))]"]);
        assert_eq!(cfgs("a.deep"), ["#[cfg(bitsos_fd_measure)]"]);
        crate::util::unstick(&root);
    }

    /// A function name two functions share gives no proves line, never a guess.
    #[test]
    fn a_name_two_functions_share_has_no_doc_line() {
        let src = "/// one\nfn t() {}\nmod m {\n    /// two\n    fn t() {}\n}\nktest!(\"a.b\", Safe, t);\n";
        assert_eq!(scan_text(Path::new("y.rs"), src)[0].proves, None);
    }
}

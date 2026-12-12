use crate::common::*;

const LIB: &str = "pub fn real() -> u8 {
    // the one value
    1
}

#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        assert_eq!(super::real(), 1);
    }
}
";

struct Repo {
    t: Tmp,
    base: String,
}

impl Repo {
    fn new(tag: &str) -> Repo {
        let t = Tmp::new(tag);
        t.repo("r", &[("src/lib.rs", LIB), ("plan/notes.md", "a\n"), ("host/tests/x/10-a.sh", "true\n")]);
        let base = t.git("r", &["rev-parse", "HEAD"]);
        Repo { t, base }
    }

    /// A commit on a new branch from the base with these files changed (an empty text deletes the file).
    fn head(&self, name: &str, files: &[(&str, &str)]) -> String {
        self.t.git("r", &["checkout", "--quiet", "-b", name, &self.base]);
        for (f, _) in files.iter().filter(|(_, t)| t.is_empty()) {
            self.t.git("r", &["rm", "--quiet", f]);
        }
        let keep: Vec<_> = files.iter().filter(|(_, t)| !t.is_empty()).copied().collect();
        self.t.commit("r", &keep, name)
    }

    fn judge(&self, base: &str, head: &str) -> (i32, String) {
        let mut c = self.t.bash(&[&script("second-run.sh"), base, head]);
        // Its own target folder: the cargo that runs these tests holds the workspace's.
        c.current_dir(self.t.p("r")).env("CARGO_TARGET_DIR", desk().join("../../target/desk-second-run-test"));
        run(c)
    }
}

/// A changed line of product code makes a second full run due (exit 10) and names the file.
#[test]
fn a_product_change_makes_a_second_run_due() {
    let r = Repo::new("sr-product");
    let h = r.head("p", &[("src/lib.rs", &LIB.replace("    1\n", "    2\n"))]);
    let (code, out) = r.judge(&r.base, &h);
    assert_eq!(code, 10, "{out}");
    assert!(out.contains("second-run: product: src/lib.rs (code outside test code changed (old line 3))"), "{out}");
    assert!(out.contains("SECOND FULL RUN DUE"), "{out}");
}

/// Changes inside #[cfg(test)] code, of a test file, a document, or only a comment need no second run (exit 0);
/// each is named in its group and a removed #[test] and a removed scenario are counted.
#[test]
fn tests_documents_and_comments_need_no_second_run() {
    let r = Repo::new("sr-test");
    let inside = LIB.replace("assert_eq!(super::real(), 1);", "assert_eq!(super::real(), 1, \"the value\");");
    let h = r.head("t", &[("src/lib.rs", &inside), ("plan/notes.md", "b\n"), ("src/a_ktest.rs", "fn k() {}\n")]);
    let (code, out) = r.judge(&r.base, &h);
    assert_eq!(code, 0, "{out}");
    for want in ["second-run: test: src/lib.rs", "second-run: test: src/a_ktest.rs", "second-run: docs: plan/notes.md", "no second full run"] {
        assert!(out.contains(want), "no {want:?} in {out}");
    }
    let comment = LIB.replace("// the one value", "// the only value");
    let gone = "pub fn real() -> u8 {\n    // the one value\n    1\n}\n\n#[cfg(test)]\nmod tests {\n}\n";
    let h = r.head("c", &[("src/lib.rs", &comment)]);
    let (code, out) = r.judge(&r.base, &h);
    assert!(code == 0 && out.contains("second-run: comments only: src/lib.rs"), "{code}: {out}");
    let h = r.head("g", &[("src/lib.rs", gone), ("host/tests/x/10-a.sh", "")]);
    let (code, out) = r.judge(&r.base, &h);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("#[test] +0/-1, ktest! +0/-0, scenario scripts +0/-1"), "{out}");
}

/// One hunk that reaches from product code into the test module counts as product.
#[test]
fn a_hunk_half_in_test_code_is_product() {
    let r = Repo::new("sr-mixed");
    let mixed = LIB.replace("    1\n}\n\n#[cfg(test)]\nmod tests {\n", "    5\n} \n// gap\n#[cfg(test)] \nmod tests  {\n");
    let h = r.head("m", &[("src/lib.rs", &mixed)]);
    let (code, out) = r.judge(&r.base, &h);
    assert!(code == 10 && out.contains("second-run: product: src/lib.rs"), "{code}: {out}");
}

/// An unknown commit, or a gate commit that is not an ancestor of the head, gives exit 2 and no verdict.
#[test]
fn unknown_or_unrelated_commits_cannot_be_judged() {
    let r = Repo::new("sr-none");
    let h = r.head("n", &[("plan/notes.md", "c\n")]);
    let (code, out) = r.judge("0123456789abcdef0123456789abcdef01234567", &h);
    assert!(code == 2 && out.contains("names no commit") && !out.contains("verdict"), "{code}: {out}");
    let (code, out) = r.judge(&h, &r.base);
    assert!(code == 2 && out.contains("is not an ancestor"), "{code}: {out}");
    let (code, out) = r.judge(&r.base, &r.base);
    assert!(code == 0 && out.contains("0 file(s) changed"), "{code}: {out}");
}

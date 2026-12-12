//! What a changed path is by its name alone. A Rust file outside the test paths is read hunk by hunk
//! (`crate::verdict`), because most product files carry inline `#[cfg(test)]` code.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByPath {
    /// The desk's own tools and the lane scripts: no product code, no gate test.
    Desk,
    /// Text for people (`*.md`, `LICENSE*`).
    Docs,
    /// A test file or folder as a whole.
    Test,
    /// A Rust file to be read hunk by hunk.
    Rust,
    /// Everything else: code, manifests, the gate itself (host/xtask/src), ports, packaging, data a test may read.
    Product,
}

/// A module or file stem that only tests use: `tests`, `test`, `ktests`, `*_test(s)`, `*_ktest(s)`, `ktest_*`,
/// `ktests_*`. `ktest` alone is not one: it is xtask's ktest runner and the kernel's test framework.
pub fn test_module_name(stem: &str) -> bool {
    matches!(stem, "tests" | "test" | "ktests")
        || ["_test", "_tests", "_ktest", "_ktests"].iter().any(|s| stem.ends_with(s))
        || stem.starts_with("ktest_")
        || stem.starts_with("ktests_")
}

pub fn by_path(path: &str) -> ByPath {
    if path.starts_with("host/desk/") || path.starts_with("plan/workflows/") {
        return ByPath::Desk;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if name.ends_with(".md") || name.starts_with("LICENSE") {
        return ByPath::Docs;
    }
    let dirs: Vec<&str> = path.split('/').collect();
    let in_test_dir = path.starts_with("host/tests/")
        || dirs[..dirs.len() - 1].iter().any(|d| matches!(*d, "tests" | "fixtures" | "ktests"));
    if in_test_dir {
        return ByPath::Test;
    }
    match name.strip_suffix(".rs") {
        Some(stem) if test_module_name(stem) => ByPath::Test,
        Some(_) => ByPath::Rust,
        None => ByPath::Product,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test files are told by their folders and names (tests/, ktests, _tests.rs, fixtures).
    #[test]
    fn test_paths_and_names() {
        for p in [
            "host/tests/mm/81-load-long.sh",
            "crates/acpi/src/tests/cst.rs",
            "user/lib/bitspkg/tests/clean.rs",
            "crates/dcn314-regs/fixtures/p1.txt",
            "crates/net/src/ktests/netns.rs",
            "crates/mm/src/around_ktest.rs",
            "crates/console-cmds/src/ktests_pty.rs",
            "crates/x/src/ktest_frames.rs",
            "host/xtask/src/image_tests.rs",
            "crates/dcn401-regs/src/tests.rs",
        ] {
            assert_eq!(by_path(p), ByPath::Test, "{p}");
        }
    }

    /// The gate's own code, the test framework, manifests and build scripts count as product.
    #[test]
    fn the_gate_the_test_framework_and_manifests_are_product() {
        assert_eq!(by_path("host/xtask/src/ktest.rs"), ByPath::Rust);
        assert_eq!(by_path("crates/ktest/src/lib.rs"), ByPath::Rust);
        assert_eq!(by_path("host/xtask/src/suite.rs"), ByPath::Rust);
        for p in ["Cargo.toml", "Cargo.lock", ".cargo/config.toml", "user/ports/mesa/build.sh", "plan/hw/x/init.txt.zst", "host/gaming-pc/datalese.sh"] {
            assert_eq!(by_path(p), ByPath::Product, "{p}");
        }
    }

    /// Documents and the desk's own tools are neither product nor tests.
    #[test]
    fn documents_and_desk_tools() {
        assert_eq!(by_path("plan/notes/desk-offen.md"), ByPath::Docs);
        assert_eq!(by_path("AGENTS.md"), ByPath::Docs);
        assert_eq!(by_path("LICENSE-MIT"), ByPath::Docs);
        assert_eq!(by_path("host/desk/gate.sh"), ByPath::Desk);
        assert_eq!(by_path("plan/workflows/w64-workflow.js"), ByPath::Desk);
    }
}

//! Wave 47, item MS: tests/data/drm-load.txt is what host/gaming-pc/gx-trace-drm.py makes of Linux's load trace of
//! the RX 9070 XT (plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst); the comparison with radeonsi's calls is the
//! crate's own host test (`src/tests/rdna4ms.rs`), which reaches the fake card's backend.

use std::path::PathBuf;
use std::process::{Command, Stdio};

const LOAD: &str = include_str!("data/drm-load.txt");
const MESA: &str = include_str!("data/drm-mesa.txt");

#[test]
fn the_load_fixture_is_the_generators_from_the_trace() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().expect("the repository root");
    Command::new("zstd").arg("-V").stdout(Stdio::null()).stderr(Stdio::null()).status().expect("zstd missing (install zstd)");
    let fresh = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("drm-load.txt");
    let out = Command::new("python3")
        .current_dir(&root)
        .args(["-I", "host/gaming-pc/gx-trace-drm.py", "load", "plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst"])
        .arg(&fresh)
        .stdin(Stdio::null())
        .output()
        .expect("python3 missing (install python3)");
    assert!(out.status.success(), "the generator failed:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let fresh = std::fs::read_to_string(&fresh).expect("the fresh fixture");
    assert!(fresh == LOAD, "tests/data/drm-load.txt is stale: run python3 host/gaming-pc/gx-trace-drm.py load plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst crates/drivers/amdgpu/tests/data/drm-load.txt");
    assert!(!LOAD.contains("/home/") && !MESA.contains("/home/"));
}

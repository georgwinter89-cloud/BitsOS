//! DB5a and wave 62: the services with a cargo workspace of their own like ctxd (their crates.io set, zbus and busd,
//! stays out of user/Cargo.lock): atspid (the accessibility bus and Durchblick's bridge) and portald (the session
//! bus and the file dialog's portal), each with its test programs. Built static musl, `--locked --offline`, with
//! user/'s stable toolchain, then stripped.

use crate::util::{run_status, xdir};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Each workspace (under user/services) with the programs it gives the image.
pub const WORKSPACES: &[(&str, &[&str])] = &[("atspid", &["atspid", "atspid-fake"]), ("portald", &["portald", "portald-fake", "portald-client"])];

/// Every program of those workspaces.
pub fn programs() -> impl Iterator<Item = &'static str> {
    WORKSPACES.iter().flat_map(|(_, p)| p.iter().copied())
}

pub fn build(root: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut out = Vec::new();
    for (ws, programs) in WORKSPACES {
        let tdir = root.join("target").join(ws);
        let mut c = Command::new("cargo");
        c.current_dir(root.join("user/services").join(ws))
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("RUSTUP_TOOLCHAIN")
            .args(["build", "--release", "--locked", "--offline", "--target", "x86_64-unknown-linux-musl", "--target-dir"])
            .arg(&tdir);
        run_status(&mut c, &format!("building {ws} (user/services/{ws})"))?;
        for name in *programs {
            let built = tdir.join("x86_64-unknown-linux-musl/release").join(name);
            let dst = xdir(root).join(name);
            let tmp = xdir(root).join(format!("{name}.tmp{}", std::process::id()));
            let st = Command::new("llvm-strip").arg("-o").arg(&tmp).arg(&built).status().map_err(|e| format!("llvm-strip: {e}"))?;
            if !st.success() {
                return Err(format!("llvm-strip {} failed ({st})", built.display()));
            }
            std::fs::rename(&tmp, &dst).map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), dst.display()))?;
            out.push((name.to_string(), dst));
        }
    }
    Ok(out)
}

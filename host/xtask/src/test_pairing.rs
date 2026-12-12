//! QEMU test images only (wave 65, item MA; Georg 02.12.2026): `cargo xtask image --test-pairing` makes an image
//! whose bitsmcp has this build tree's test client paired and confirmed, and whose /data holds an MC-10 full-access
//! grant for it, in the places and forms a real stick has them after Georg paired and granted at the keyboard:
//! - `\BITSOS2\mcp\`: `server.key`, `server.crt`, `paired\first.der`, `confirmed` (bitsmcp's keys.rs, bitsinstall's
//!   access.rs) and `TEST-PAIRING.TXT`, which says what the folder is;
//! - `\BITSOS2\data.img`: the pool and ext4 the kernel makes at a first boot, with `/data/bitsos-access/grants`
//!   (host/testdata, the kernel's own code run on the host).
//!
//! The keys are made once per build tree (`target/xtask/mcp-test`, never in git) by host/tests/lib/mcp-test-keys.mjs;
//! the scenarios' key store is that folder (host/tests/lib/mcp.bash exports it as BITSOS_MCP_STORE). A second key
//! (`mcp-test/ungranted`, W65-1) is paired as `paired\second.der` but neither confirmed nor granted: what a client
//! without full access may not do is tested with it. Nothing is
//! prepared without the flag, and every release path refuses an ESP tree that carries any of it
//! (`refuse_prepared`): no prepared pairing or grant may reach a real machine.
use crate::util::*;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The test keys below `target/xtask`.
pub const STORE: &str = "mcp-test";
/// Written last by mcp-test-keys.mjs: a store without it is from before W65-1 and is made anew.
const LAST: &str = "stick/paired/second.der";
/// What an ESP tree of a prepared image holds beyond a plain one.
pub const PREPARED: [&str; 2] = ["BITSOS2/mcp", "BITSOS2/data.img"];
/// The size of the data volume when the CONFIG names none (the smallest the scenarios use).
const DEFAULT_MB: u64 = 64;
const MARKER: &str = "TEST-PAIRING.TXT";
const MARKER_TEXT: &str = "QEMU test image (cargo xtask image --test-pairing): this folder pairs the build tree's test key\r\n\
with bitsmcp, and data.img holds full access for it. Never for a real machine; every release path refuses it.\r\n";

pub fn store(root: &Path) -> PathBuf {
    xdir(root).join(STORE)
}

/// The CONFIG lines of a prepared image: the service mode added (the pairing is bitsmcp's), and the size of its
/// data volume with the grant. `data_img_mb=0` (/data on an NVMe window, or none): no data.img, the pairing only;
/// the scenario puts the grant into its window's pool itself (host/tests/lib/mcp.bash `mcp_grant_window`).
pub fn config(extra: &[String]) -> Result<(Vec<String>, Option<u64>), String> {
    let mut v = extra.to_vec();
    match extra.iter().rev().find_map(|l| l.strip_prefix("mcp=")).map(str::trim) {
        None => v.push(String::from("mcp=service")),
        Some("service") => {}
        Some(m) => return Err(format!("--test-pairing: mcp={m} in the CONFIG; the prepared pairing is the service's (mcp=service)")),
    }
    let mb = match extra.iter().rev().find_map(|l| l.strip_prefix("data_img_mb=")).map(str::trim) {
        None => Some(DEFAULT_MB),
        Some(s) => match s.parse::<u64>() {
            Ok(0) => None,
            Ok(n) if (32..=4095).contains(&n) => Some(n),
            _ => return Err(format!("--test-pairing: data_img_mb={s}: 32 to 4095 (fs-ext4 data.rs)")),
        },
    };
    Ok((v, mb))
}

/// The test keys, made once (under a lock: parallel scenarios build images at the same time).
fn keys(root: &Path) -> Result<PathBuf, String> {
    let x = xdir(root);
    std::fs::create_dir_all(&x).map_err(|e| format!("{}: {e}", x.display()))?;
    let _lock = lock_file(&x.join("mcp-test.lock"))?;
    let dir = store(root);
    if dir.join("stick/confirmed").is_file() && dir.join(LAST).is_file() {
        return Ok(dir);
    }
    // A cut earlier run left a part: made again whole (no image carries a half store).
    clear_dir(&dir)?;
    let tmp = x.join(format!("mcp-test.new{}", std::process::id()));
    clear_dir(&tmp)?;
    run_status(Command::new("node").current_dir(root).arg("host/tests/lib/mcp-test-keys.mjs").arg(&tmp), "making the QEMU test keys (node)")?;
    std::fs::rename(&tmp, &dir).map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), dir.display()))?;
    Ok(dir)
}

/// The client key the stick's `confirmed` names.
fn client(stick: &Path) -> Result<String, String> {
    let f = stick.join("confirmed");
    let t = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
    let fp = t.trim();
    if fp.len() != 64 || !fp.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(format!("{}: holds no client key", f.display()));
    }
    Ok(fp.to_string())
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for e in list_dir(from)? {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() {
            copy_tree(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst).map_err(|e| format!("copy {} -> {}: {e}", src.display(), dst.display()))?;
        }
    }
    Ok(())
}

/// Puts the pairing and (with `mb`) the data volume with the grant into the ESP tree `esp`.
pub fn place(root: &Path, esp: &Path, mb: Option<u64>) -> Result<(), String> {
    let stick = keys(root)?.join("stick");
    let fp = client(&stick)?;
    let mcp = esp.join(PREPARED[0]);
    copy_tree(&stick, &mcp)?;
    std::fs::write(mcp.join(MARKER), MARKER_TEXT).map_err(|e| format!("{}: {e}", mcp.join(MARKER).display()))?;
    let Some(mb) = mb else {
        println!("test-pairing: data_img_mb=0: the pairing only; the grant comes with the NVMe window's pool (mcp_grant_window)");
        return Ok(());
    };
    run_status(cargo(root).args(["build", "-q", "-p", "testdata"]), "building host/testdata")?;
    let tool = root.join("target/debug/testdata");
    run_status(Command::new(&tool).arg(esp.join(PREPARED[1])).arg(mb.to_string()).arg(&fp), "making the data volume with the test grant")
}

/// Refuses an ESP tree (a release's, a pushed bundle's source) that carries a prepared pairing or data volume, or
/// anything else at their places: a release never brings a key folder or a data volume.
pub fn refuse_prepared(esp: &Path) -> Result<(), String> {
    for rel in PREPARED {
        let p = esp.join(rel);
        match absent(std::fs::symlink_metadata(&p)) {
            Ok(None) => {}
            Ok(Some(_)) => {
                let test = esp.join(PREPARED[0]).join(MARKER).exists();
                return Err(format!(
                    "{} is there{}: no prepared pairing, key folder or data volume goes into a release",
                    p.display(),
                    if test { " (a QEMU test image: cargo xtask image --test-pairing)" } else { "" }
                ));
            }
            Err(e) => return Err(format!("{}: {e}; a release is not made from a tree that cannot be checked", p.display())),
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "test_pairing_tests.rs"]
mod tests;

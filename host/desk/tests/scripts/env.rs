use crate::common::*;

const SCRIPTS: &[&str] =
    &["build.sh", "env.sh", "envlib.sh", "fullrun.sh", "gate.sh", "install.sh", "lib.sh", "mcp.sh", "release.sh", "second-run.sh", "worktree.sh"];

/// Every desk script is valid bash, and the folder holds exactly the documented set.
#[test]
fn every_script_parses() {
    let mut found: Vec<String> = std::fs::read_dir(desk())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".sh"))
        .collect();
    found.sort();
    assert_eq!(found, SCRIPTS);
    for s in SCRIPTS {
        let (code, out) = run({
            let mut c = std::process::Command::new("bash");
            c.args(["-n", &script(s)]);
            c
        });
        assert_eq!(code, 0, "{s}: {out}");
    }
}

fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != "target") {
                walk(&p, out);
            }
        } else {
            out.push(p);
        }
    }
}

/// True when `t` holds six colon-separated pairs of hex digits (a MAC address).
fn has_mac(t: &str) -> bool {
    let b = t.as_bytes();
    (0..b.len().saturating_sub(16)).any(|i| (0..6).all(|k| b[i + 3 * k].is_ascii_hexdigit() && b[i + 3 * k + 1].is_ascii_hexdigit() && (k == 5 || b[i + 3 * k + 2] == b':')))
}

/// No file of the desk folder names the home of the user who runs the tests, a real address of the home network, a
/// MAC address or a token or key; and the secret scan is not copied in. The words are put together at run time, so
/// this file does not hold them either.
#[test]
fn no_machine_values_in_the_desk_folder() {
    let home = std::env::var("HOME").unwrap();
    assert!(home.starts_with('/') && home.matches('/').count() >= 2, "HOME {home:?} is no absolute home path, so nothing can be searched for");
    let words = [
        format!("{home}/"),
        ["192", "168", "178", ""].join("."),
        ["192", "168", "1", ""].join("."),
        ["gh", "p_"].concat(),
        ["sk", "-ant"].concat(),
        ["PRIVATE", " KEY"].concat(),
    ];
    let mut files = Vec::new();
    walk(&desk(), &mut files);
    assert!(files.len() >= SCRIPTS.len() + 8, "the walk found only {} files", files.len());
    for f in files {
        assert!(!f.ends_with("desk-secret-scan.py"), "the secret scan is copied into git: {}", f.display());
        let t = String::from_utf8_lossy(&std::fs::read(&f).unwrap()).to_string();
        for w in &words {
            assert!(!t.contains(w.as_str()), "{} holds {w:?}", f.display());
        }
        assert!(!has_mac(&t), "{} holds a MAC address", f.display());
    }
    let mac = ["0a", "1B", "2c", "3D", "4e", "5F"].join(":");
    assert!(has_mac(&format!("x {mac} y")) && !has_mac("12:34:56"), "the MAC search itself");
}

fn fake_worktree(t: &Tmp, lane: &str) {
    std::fs::create_dir_all(t.p("checkout/user/sysroot/out/sysroot")).unwrap();
    t.repo("wt", &[("a.txt", "a\n")]);
    std::fs::write(t.p("wt/.lane"), format!("{lane}\n")).unwrap();
}

/// Sourced, env.sh sets the target folder, lane, jobs, sysroot, wave and the shared compiler cache, clears the
/// display and test-key variables and changes into the worktree.
#[test]
fn env_sh_sets_the_desk_environment() {
    let t = Tmp::new("env");
    fake_worktree(&t, "us");
    let mut c = t.bash(&["-c", &format!(". {} w59 {} US && env && echo pwd=$PWD", script("env.sh"), t.s("wt"))]);
    c.env("DISPLAY", ":9").env("BITSOS_UPDATE_PUBKEY_FILE", "/x").env("BITSOS_ROOT", "/y");
    let (code, out) = run(c);
    assert_eq!(code, 0, "{out}");
    for want in [
        format!("CARGO_TARGET_DIR={}/target", t.s("wt")),
        "BITSOS_LANE=US".into(),
        "CARGO_BUILD_JOBS=6".into(),
        "DESK_WAVE=w59".into(),
        "RUSTC_WRAPPER=sccache".into(),
        "SCCACHE_DIR=/daten/claude-v2/sccache".into(),
        "SCCACHE_CACHE_SIZE=40G".into(),
        "CARGO_INCREMENTAL=0".into(),
        format!("V2_SYSROOT={}/user/sysroot/out/sysroot", t.s("checkout")),
        format!("pwd={}", t.s("wt")),
    ] {
        assert!(out.lines().any(|l| l == want), "no {want:?} in {out}");
    }
    for gone in ["DISPLAY=", "BITSOS_UPDATE_PUBKEY_FILE=", "BITSOS_ROOT="] {
        assert!(!out.lines().any(|l| l.starts_with(gone)), "{gone} still set: {out}");
    }
}

/// A wrong lane, a missing .lane, a bad wave name or a missing sysroot is refused with exit 2, and the caller's
/// shell keeps running unchanged; run instead of sourced, env.sh says so and exits 2.
#[test]
fn env_sh_refuses_and_leaves_the_shell_alone() {
    let t = Tmp::new("env-no");
    fake_worktree(&t, "us");
    let src = |args: &str| {
        let line = format!(". {} {args}; echo \"after=$? target=${{CARGO_TARGET_DIR-unset}} pwd=$PWD\"", script("env.sh"));
        run(t.bash(&["-c", &line]))
    };
    let wt = t.s("wt");
    let (_, out) = src(&format!("w59 {wt} xx"));
    assert!(out.contains(".lane says 'us', not 'xx'") && out.contains("after=2 target=unset"), "{out}");
    let (_, out) = src(&format!("W59 {wt} us"));
    assert!(out.contains("is not a name") && out.contains("after=2 target=unset"), "{out}");
    let (_, out) = src("w59 /nonexistent us");
    assert!(out.contains("is not a git worktree") && out.contains("after=2"), "{out}");
    let (_, out) = src("w59");
    assert!(out.contains("usage") && out.contains("after=2"), "{out}");
    std::fs::remove_file(t.p("wt/.lane")).unwrap();
    let (_, out) = src(&format!("w59 {wt} us"));
    assert!(out.contains("has no .lane file") && out.contains("after=2"), "{out}");
    std::fs::write(t.p("wt/.lane"), "us\n").unwrap();
    std::fs::remove_dir_all(t.p("checkout/user")).unwrap();
    let (_, out) = src(&format!("w59 {wt} us"));
    assert!(out.contains("sysroot") && out.contains("after=2") && out.contains(&format!("pwd={}\n", t.0.display())), "{out}");
    let (code, out) = run(t.bash(&[&script("env.sh"), "w59", &wt, "us"]));
    assert!(code == 2 && out.contains("must be sourced"), "{code}: {out}");
}

//! At boot settingsd starts (1.6 s) before the kernel decided whether the stick may be written (2.8 s, `fat
//! stick.decided`); until then the stick is read-only and `/sys/bitsos/stick` says `deciding`. That refusal is no
//! fault: the fallback says so in a quiet line, never warns while it waits, does not touch the stick until the
//! decision, and says in one Info line that it went on. A stick that stays read-only after the decision, or a
//! decision that never ends, is still warned about plainly. The stick's refusal is a folder settingsd's user may
//! not write (mode 0555), so these tests need a user whose writes that stops (not root).

mod common;
use common::*;
use settingsd::json::Json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

type Lines = Arc<Mutex<Vec<String>>>;

fn stick_says(env: &Env, line: &str) {
    std::fs::write(env.paths.sys.join("stick"), line).unwrap();
}

fn mode(p: &Path, m: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
}

fn lines(ev: &Lines) -> Vec<String> {
    ev.lock().unwrap().clone()
}

fn count(ev: &Lines, start: &str) -> usize {
    lines(ev).iter().filter(|l| l.starts_with(start)).count()
}

/// The lines settingsd writes as warnings on these paths: a fallback for a plain reason, a failed resync, a hang.
fn warnings(ev: &Lines) -> Vec<String> {
    let quiet = |l: &str| ["deciding: ", "busy: "].iter().any(|w| l.starts_with(&format!("settingsd fallback reason=\"{w}")));
    let plain_fallback = |l: &str| l.starts_with("settingsd fallback reason=") && !quiet(l);
    lines(ev).into_iter().filter(|l| plain_fallback(l) || l.contains("resync.failed") || l.contains("hung?") || l.contains("stuck=")).collect()
}

fn reason(r: &settingsd::registry::Registry) -> String {
    r.status().str("reason").unwrap_or_default().to_string()
}

/// A start on a stick that the kernel still decides about: read-only, no settings folder yet (a fresh stick).
fn start_deciding(name: &str) -> (Env, settingsd::registry::Registry, Lines) {
    let env = Env::new(name, true);
    stick_says(&env, "deciding\n");
    mode(&env.paths.stick, 0o555);
    let (r, ev) = env.open();
    assert_eq!(r.status().str("place"), Some("fallback"), "this test needs a user whose writes a read-only folder stops (not root)");
    (env, r, ev)
}

/// A start before the decision waits on the fallback without a warning and goes on with one Info line.
#[test]
fn a_start_before_the_decision_waits_quietly_and_goes_on_with_one_info_line() {
    let (env, mut r, ev) = start_deciding("deciding-start");
    assert!(reason(&r).starts_with("deciding: "), "{}", reason(&r));
    assert_eq!(count(&ev, "settingsd fallback reason=\"deciding: "), 1, "{:?}", lines(&ev));
    r.set("theme.radius", &Json::Int(9), &WHO).unwrap();
    // However often the ticker comes while the kernel decides: no try, no warning.
    for _ in 0..3 {
        assert!(!r.tick_now(), "the stick was tried while the kernel decided");
    }
    assert!(warnings(&ev).is_empty(), "{:?}", warnings(&ev));
    mode(&env.paths.stick, 0o755);
    stick_says(&env, "rw\n");
    assert!(until(10, || {
        r.tick_now();
        r.status().str("place") == Some("stick")
    }));
    assert!(env.stick_file("settings/theme.toml").contains("theme.radius = 9"));
    assert!(warnings(&ev).is_empty(), "{:?}", warnings(&ev));
    let back: Vec<String> = lines(&ev).into_iter().filter(|l| l.starts_with("settingsd back_on_stick ")).collect();
    assert_eq!(back.len(), 1, "{back:?}");
    assert!(back[0].contains("keys=1 ") && back[0].ends_with(" after=decision"), "{back:?}");
}

/// The settings folder is there, so the start reads the stick; the first write meets the undecided stick.
#[test]
fn a_write_before_the_decision_moves_aside_quietly() {
    let env = Env::new("deciding-write", true);
    let dir = env.paths.stick.join("settings");
    std::fs::create_dir_all(&dir).unwrap();
    stick_says(&env, "deciding\n");
    let (mut r, ev) = env.open();
    assert_eq!(r.status().str("place"), Some("stick"));
    mode(&dir, 0o555);
    let a = r.set("theme.radius", &Json::Int(5), &WHO).unwrap();
    assert_eq!(a.str("stored"), Some("fallback"), "this test needs a user whose writes a read-only folder stops (not root)");
    assert!(reason(&r).starts_with("deciding: "), "{}", reason(&r));
    assert!(!r.tick_now());
    assert!(warnings(&ev).is_empty(), "{:?}", warnings(&ev));
    mode(&dir, 0o755);
    stick_says(&env, "rw\n");
    assert!(until(10, || {
        r.tick_now();
        r.status().str("place") == Some("stick")
    }));
    assert!(env.stick_file("settings/theme.toml").contains("theme.radius = 5"));
    assert!(warnings(&ev).is_empty(), "{:?}", warnings(&ev));
    assert_eq!(count(&ev, "settingsd back_on_stick "), 1, "{:?}", lines(&ev));
}

/// A stick that stays read-only after the decision is warned about plainly, once.
#[test]
fn a_stick_that_stays_read_only_after_the_decision_is_warned_plainly() {
    let (env, mut r, ev) = start_deciding("deciding-ro");
    stick_says(&env, "ro the stick's identity is not confirmed\n");
    assert!(until(10, || {
        r.tick_now();
        !warnings(&ev).is_empty()
    }));
    let w = warnings(&ev);
    assert!(w.len() == 1 && w[0].starts_with("settingsd fallback reason=\"") && w[0].contains(&env.paths.stick.display().to_string()), "{w:?}");
    assert!(!reason(&r).starts_with("deciding: "), "{}", reason(&r));
    assert_eq!(count(&ev, "settingsd back_on_stick "), 0, "{:?}", lines(&ev));
    mode(&env.paths.stick, 0o755);
}

/// A decision that never ends: past the limit the refusal is warned, and the quiet wait does not begin again.
#[test]
fn a_decision_past_the_limit_is_warned_and_not_waited_for_again() {
    let (env, mut r, ev) = start_deciding("deciding-max");
    r.set_busy_max(std::time::Duration::from_millis(800));
    std::thread::sleep(std::time::Duration::from_millis(900));
    assert!(r.tick_now(), "past the limit the stick is tried");
    assert_eq!(warnings(&ev).len(), 1, "{:?}", lines(&ev));
    assert!(!reason(&r).starts_with("deciding: "), "{}", reason(&r));
    for _ in 0..5 {
        r.tick_now();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(count(&ev, "settingsd resync.waiting reason=deciding"), 0, "{:?}", lines(&ev));
    assert_eq!(warnings(&ev).len(), 1, "the refusal is said once: {:?}", lines(&ev));
    mode(&env.paths.stick, 0o755);
}

/// Decided, and the kernel makes data.img at once (a fresh stick): the wait goes on for that write, said in one quiet
/// line, and ends as that wait ends.
#[test]
fn a_decision_followed_by_data_img_waits_on_for_that_write_quietly() {
    let (env, mut r, ev) = start_deciding("deciding-busy");
    r.set("theme.radius", &Json::Int(4), &WHO).unwrap();
    mode(&env.paths.stick, 0o755);
    stick_says(&env, "rw\n");
    std::fs::write(env.paths.data_state(), "creating\n").unwrap();
    for _ in 0..3 {
        assert!(!r.tick_now(), "the stick was tried while the kernel made data.img");
    }
    assert!(reason(&r).starts_with("busy: "), "{}", reason(&r));
    assert_eq!(count(&ev, "settingsd fallback reason=\"busy: "), 1, "{:?}", lines(&ev));
    std::fs::write(env.paths.data_state(), "mounted pool rw created\n").unwrap();
    assert!(until(10, || {
        r.tick_now();
        r.status().str("place") == Some("stick")
    }));
    assert!(env.stick_file("settings/theme.toml").contains("theme.radius = 4"));
    assert!(warnings(&ev).is_empty(), "{:?}", warnings(&ev));
    let back: Vec<String> = lines(&ev).into_iter().filter(|l| l.starts_with("settingsd back_on_stick ")).collect();
    assert!(back.len() == 1 && !back[0].contains("after=decision"), "{back:?}");
}

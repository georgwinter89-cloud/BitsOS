use super::*;
use std::sync::Mutex;

fn eperm(_: Resource, _: u64, _: u64) -> std::io::Result<()> {
    Err(std::io::Error::from_raw_os_error(1))
}

fn unlimited(_: Resource) -> std::io::Result<(u64, u64)> {
    Ok((rlimit::INFINITY, rlimit::INFINITY))
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ctxd-pool-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The answers of a worker to one request per path.
fn answers(k: &Kernel, unbound: Option<String>, cpu_secs: u64, paths: &[&Path]) -> Vec<Response> {
    let input: String =
        paths.iter().map(|p| format!("{}\n", serde_json::to_string(&Request { path: p.to_path_buf(), max_text_bytes: 1 << 20 }).unwrap())).collect();
    let mut out = Vec::new();
    assert_eq!(answer(k, unbound, cpu_secs, input.as_bytes(), &mut out), 0);
    String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn own_cpu_time_is_readable() {
    assert!(cpu_seconds(Path::new("/proc/self/stat")).is_ok());
}

#[test]
fn the_limits_are_set_as_before() {
    let got = Mutex::new(Vec::new());
    let set = |r: Resource, s: u64, h: u64| {
        got.lock().unwrap().push((r, s, h));
        Ok(())
    };
    let k = Kernel { set: &set, get: &unlimited, stat: Path::new("/proc/self/stat") };
    limit(&k, 1024).unwrap();
    limit(&k, 0).unwrap();
    let want = [(Resource::AS, 1024 << 20, 1024 << 20), (Resource::NOFILE, 16, 16), (Resource::FSIZE, 0, 0), (Resource::NOFILE, 16, 16), (Resource::FSIZE, 0, 0)];
    assert_eq!(*got.lock().unwrap(), want);
    got.lock().unwrap().clear();
    let d = scratch("everyday");
    let f = d.join("brief.txt");
    std::fs::write(&f, "Lieber Georg, die Rechnung liegt bei.").unwrap();
    let r = answers(&k, None, 7, &[&f, &d.join("gibt-es-nicht.txt")]);
    assert!(r[0].ok.as_ref().is_some_and(|e| e.text.contains("Rechnung")), "{:?}", r[0].err);
    let used = cpu_seconds(k.stat).unwrap();
    let cpu = got.lock().unwrap().clone();
    assert!(cpu.len() == 2 && cpu.iter().all(|&(r, s, h)| r == Resource::CPU && (used + 8..=used + 9).contains(&s) && h == rlimit::INFINITY), "{cpu:?}");
    // A file that is not there is the file's own failure, not the worker's.
    assert_eq!((r[1].ok.is_none(), r[1].err.as_deref()), (true, Some("read: entity not found")));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_limit_that_cannot_be_set_extracts_nothing_and_says_which() {
    let k = Kernel { set: &eperm, get: &unlimited, stat: Path::new("/proc/self/stat") };
    let why = limit(&k, 1024).unwrap_err();
    assert_eq!(why, "AS: Operation not permitted (os error 1)");
    assert_eq!(limit(&k, 0).unwrap_err(), "NOFILE: Operation not permitted (os error 1)");
    let d = scratch("unbound");
    let f = d.join("brief.txt");
    std::fs::write(&f, "Lieber Georg, die Rechnung liegt bei.").unwrap();
    let r = answers(&k, Some(why), 0, &[&f, &f]);
    assert_eq!(r.len(), 2);
    for a in &r {
        assert_eq!((a.ok.is_none(), a.err.as_deref()), (true, Some("no_limits: AS: Operation not permitted (os error 1)")));
    }
    // The CPU limit of each file: a refused call refuses that file.
    let ok_set = |_: Resource, _: u64, _: u64| Ok(());
    let fail_get = |_: Resource| Err(std::io::Error::from_raw_os_error(1));
    let r = answers(&Kernel { set: &eperm, get: &unlimited, stat: k.stat }, None, 5, &[&f]);
    assert_eq!(r[0].err.as_deref(), Some("no_limits: CPU: Operation not permitted (os error 1)"));
    let r = answers(&Kernel { set: &ok_set, get: &fail_get, stat: k.stat }, None, 5, &[&f]);
    assert_eq!((r[0].ok.is_none(), r[0].err.as_deref()), (true, Some("no_limits: CPU: Operation not permitted (os error 1)")));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_stat_that_cannot_be_read_extracts_nothing() {
    let d = scratch("stat");
    let f = d.join("brief.txt");
    std::fs::write(&f, "Lieber Georg, die Rechnung liegt bei.").unwrap();
    let ok_set = |_: Resource, _: u64, _: u64| Ok(());
    // A folder in place of the file is unreadable for root too.
    let r = answers(&Kernel { set: &ok_set, get: &unlimited, stat: &d }, None, 5, &[&f]);
    assert_eq!((r[0].ok.is_none(), r[0].err.clone()), (true, Some(format!("no_limits: {}: Is a directory (os error 21)", d.display()))));
    let garbage = d.join("stat");
    std::fs::write(&garbage, "1 (ctxd) R 0 0 kein zahl").unwrap();
    let r = answers(&Kernel { set: &ok_set, get: &unlimited, stat: &garbage }, None, 5, &[&f]);
    assert_eq!((r[0].ok.is_none(), r[0].err.clone()), (true, Some(format!("no_limits: {}: not a stat line", garbage.display()))));
    // No CPU limit asked for (0): nothing is read, the file is extracted.
    let r = answers(&Kernel { set: &ok_set, get: &unlimited, stat: &d }, None, 0, &[&f]);
    assert!(r[0].ok.is_some(), "{:?}", r[0].err);
    let _ = std::fs::remove_dir_all(&d);
}

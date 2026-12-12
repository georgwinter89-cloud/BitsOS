//! PACKAGES.md 6.7 step 1 through bitspkgd's `plan`: the reply names what stays out of the closure (`left_out`,
//! and the plan's text), from the source's file lists, before anything is downloaded.

#[path = "../../../tools/bitspkg/tests/common/repodata.rs"]
mod repodata;

use settingsd::json::Json;
use std::path::Path;

const SHA: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

fn desc(n: &str, dep: &str) -> (String, String) {
    let deps = if dep.is_empty() { String::new() } else { format!("%DEPENDS%\n{dep}\n\n") };
    (format!("{n}-1.0-1/desc"), format!("%FILENAME%\n{n}-1.0-1-x86_64.pkg.tar.zst\n\n%NAME%\n{n}\n\n%VERSION%\n1.0-1\n\n%ARCH%\nx86_64\n\n%CSIZE%\n10\n\n%ISIZE%\n20\n\n%SHA256SUM%\n{SHA}\n\n{deps}"))
}

/// bitspkgd's plan reply names each package left out, with its source, version, who needed it and why.
#[test]
fn the_plan_reply_names_the_packages_left_out() {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bitspkgd-left-out");
    let _ = std::fs::remove_dir_all(&d);
    let sync = d.join("root/data/bitspkg/sync");
    std::fs::create_dir_all(&sync).unwrap();
    std::fs::write(sync.join("fixture.db"), repodata::tar(&[desc("foot", "svc"), desc("svc", "")])).unwrap();
    let units: &[&str] = &["usr/lib/systemd/system/svc.service"];
    std::fs::write(sync.join("fixture.files"), repodata::tar(&repodata::files_entries(&[("foot", "1.0-1", SHA, &["usr/bin/foot"]), ("svc", "1.0-1", SHA, units)]))).unwrap();
    let src = d.join("src.toml");
    std::fs::write(&src, "[[source]]\nname = \"fixture\"\nservers = [\"http://127.0.0.1:9/$repo\"]\nsig_db = \"optional\"\nkeyring = \"archlinux\"\n").unwrap();
    let cx = std::sync::Arc::new(bitspkgd::Ctx::new(d.join("root"), Some(None), Some(src)));
    let mut got = Vec::new();
    bitspkgd::ops::handle(&cx, &|| bitspkgd::peer::Right::Read("test".into()), None, r#"{"op":"plan","action":"install","name":"foot"}"#, &mut |j| {
        got.push(j.clone());
        true
    });
    let r = got.pop().unwrap();
    assert_eq!(r.get("installable").and_then(Json::as_bool), Some(true), "{r:?}");
    let Some(Json::Arr(left)) = r.get("left_out") else { panic!("no left_out: {r:?}") };
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!((left[0].str("repo"), left[0].str("name"), left[0].str("version")), (Some("fixture"), Some("svc"), Some("1.0-1")));
    assert_eq!(left[0].get("needed_by"), Some(&Json::Arr(vec![Json::Str("foot".into())])));
    assert!(left[0].str("why").is_some_and(|w| w.starts_with("besteht nur aus Systemdiensten")), "{left:?}");
    assert!(r.str("text").is_some_and(|t| t.contains("Hinweis: fixture/svc 1.0-1 bleibt draußen")), "{r:?}");
    let _ = std::fs::remove_dir_all(&d);
}

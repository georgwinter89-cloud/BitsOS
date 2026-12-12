//! PACKAGES.md 6.7 step 1 (Georg 27.11.2026): a package below the top level whose source's file list holds only
//! system services stays out of the closure with what only it needed, the plan names each before any download;
//! a system package as the program, as a Zusatz, or one with kernel modules is refused. Hand-made indexes whose
//! file lists are read by the real `.files` reader (common/universe.rs).
mod common;

use bitspkg::kind::Kind;
use bitspkg::repo::resolve::policy::Prefs;
use bitspkg::repo::resolve::{Closure, Universe};
use bitspkg::repo::sources::Level;
use common::universe::{idx, idx_files, names, pkg};

const UNITS: &[&str] = &["usr/lib/systemd/system/broker.service", "usr/lib/systemd/user/broker.service", "usr/share/licenses/broker-units/LICENSE"];
const BIN: &[&str] = &["usr/bin/x"];

/// The discord case in small: app -> sd (a library carrier) -> units (empty) -> broker-units (only services) ->
/// broker (a daemon) and lib; sd also needs lib itself, so lib stays; units needs only broker-units, so it goes.
fn discord_like() -> Vec<(String, bitspkg::repo::index::Index)> {
    idx_files(vec![(
        "core",
        vec![
            pkg("app", "1-1", &[("depends", &["sd", "portal"])]),
            pkg("portal", "1-1", &[("depends", &["sd"])]),
            pkg("sd", "2-1", &[("depends", &["lib", "units"])]),
            pkg("units", "3-1", &[("depends", &["broker-units"])]),
            pkg("broker-units", "3-1", &[("depends", &["lib", "broker"]), ("provides", &["units"])]),
            pkg("broker", "3-1", &[("depends", &["lib", "audit"])]),
            pkg("audit", "4-1", &[]),
            pkg("lib", "1-1", &[]),
        ],
        vec![("app", BIN), ("portal", BIN), ("sd", &["usr/bin/sd", "usr/lib/libsd.so"]), ("units", &[]), ("broker-units", UNITS), ("broker", &["usr/bin/broker"]), ("audit", &["usr/lib/libaudit.so"]), ("lib", &["usr/lib/liblib.so"])],
    )])
}

/// A package of only system services below the top stays out, and so do the packages only it needed.
#[test]
fn a_service_package_below_the_top_stays_out_with_what_only_it_needed() {
    let i = discord_like();
    let u = Universe::new(&i, Level::V3);
    let p = Closure::resolve("app", &u, &Prefs::builtin(), &[]);
    assert!(p.ok(), "{:?}", p.refused);
    let mut n = names(&p);
    n.sort();
    // units has no files at all and needs only the left-out broker-units: it stays out too (Georg 27.11.2026).
    assert_eq!(n, ["app", "lib", "portal", "sd"], "{}", p.render());
    let left: Vec<(&str, &str, Vec<String>)> = p.left_out.iter().map(|l| (l.name.as_str(), l.why.as_str(), l.needed_by.clone())).collect();
    assert_eq!(left.len(), 4, "{left:?}");
    assert_eq!((left[0].0, left[0].2.clone()), ("broker-units", vec!["units".to_string()]));
    assert!(left[0].1.starts_with("besteht nur aus Systemdiensten"), "{left:?}");
    assert_eq!(left[1], ("units", "enthält keine Dateien, und alles, was es verlangt, bleibt draußen", vec!["sd".to_string()]));
    // What only broker-units needed: broker, and audit below it; lib is needed by sd too and stays.
    let only: Vec<(&str, Vec<String>)> = left[2..].iter().map(|l| (l.0, l.2.clone())).collect();
    assert_eq!(only, [("broker", vec!["broker-units".to_string()]), ("audit", vec!["broker".to_string()])]);
    assert!(left[2..].iter().all(|l| l.1 == "nur weggelassene Pakete brauchen es"));
    // The sizes count only what is installed: four packages of 1000/3000 bytes.
    assert_eq!((p.download, p.installed), (4000, 12000));
    let text = p.render();
    assert!(text.contains("Hinweis: core/broker-units 3-1 bleibt draußen: besteht nur aus Systemdiensten, Hooks und Systemeinträgen; ein BitsOS-Programm startet keine Systemdienste (gebraucht von units)"), "{text}");
    assert!(text.contains("Hinweis: core/broker 3-1 bleibt draußen: nur weggelassene Pakete brauchen es (gebraucht von broker-units)"), "{text}");
    assert!(text.contains("Hinweis: core/audit 4-1 bleibt draußen"), "{text}");
    assert!(text.contains("Hinweis: core/units 3-1 bleibt draußen: enthält keine Dateien, und alles, was es verlangt, bleibt draußen (gebraucht von sd)"), "{text}");
    assert!(text.starts_with("Programm: app 1-1 aus core\n4 Pakete"), "{text}");
    assert!(p.packages.iter().all(|x| x.listed), "every kept package had its list");
    // pacman's own closure (no BitsOS rules) still holds everything: the rule is BitsOS's, not the resolver's.
    let mut all = names(&Closure::pacman("app", &u));
    all.sort();
    assert_eq!(all, ["app", "audit", "broker", "broker-units", "lib", "portal", "sd", "units"]);
}

/// An empty package whose needs are all left out stays out too.
#[test]
fn an_empty_package_that_only_needed_left_out_ones_stays_out_too() {
    // meta (empty) needs only inner (empty), which needs only the service package: both go, inner first; app's
    // dependency on meta counts as met. The program itself is never left out by the rule, even when empty.
    let i = idx_files(vec![(
        "core",
        vec![
            pkg("app", "1-1", &[("depends", &["meta", "lib"])]),
            pkg("meta", "1-1", &[("depends", &["inner"])]),
            pkg("inner", "1-1", &[("depends", &["svc"])]),
            pkg("svc", "1-1", &[]),
            pkg("lib", "1-1", &[]),
        ],
        vec![("app", BIN), ("meta", &["usr/"]), ("inner", &[]), ("svc", UNITS), ("lib", &["usr/lib/liblib.so"])],
    )]);
    let u = Universe::new(&i, Level::V3);
    let p = Closure::resolve("app", &u, &Prefs::builtin(), &[]);
    assert!(p.ok(), "{:?}", p.refused);
    assert_eq!(names(&p), ["lib", "app"], "{}", p.render());
    let left: Vec<(&str, Vec<String>)> = p.left_out.iter().map(|l| (l.name.as_str(), l.needed_by.clone())).collect();
    assert_eq!(left, [("svc", vec!["inner".to_string()]), ("inner", vec!["meta".to_string()]), ("meta", vec!["app".to_string()])]);
    let text = p.render();
    assert!(text.contains("Hinweis: core/meta 1-1 bleibt draußen: enthält keine Dateien, und alles, was es verlangt, bleibt draußen (gebraucht von app)"), "{text}");
    assert!(text.contains("Hinweis: core/inner 1-1 bleibt draußen: enthält keine Dateien, und alles, was es verlangt, bleibt draußen (gebraucht von meta)"), "{text}");
    let p = Closure::resolve("inner", &u, &Prefs::builtin(), &[]);
    assert_eq!(names(&p), ["inner"], "{}", p.render());
    assert_eq!(p.left_out.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["svc"]);
}

/// An empty package stays when a kept package needs it or its file list is unknown.
#[test]
fn an_empty_package_stays_when_a_kept_package_is_behind_it_or_its_list_is_unknown() {
    // half needs svc and the kept lib; both needs bus, which the left-out bus-units (pacman's first) and the kept
    // daemon provide; none needs nothing; blind has no list in its source's `.files`.
    let i = idx_files(vec![(
        "core",
        vec![
            pkg("app", "1-1", &[("depends", &["half", "both", "daemon", "none", "blind"])]),
            pkg("both", "1-1", &[("depends", &["bus"])]),
            pkg("bus-units", "1-1", &[("provides", &["bus"])]),
            pkg("daemon", "1-1", &[("provides", &["bus"])]),
            pkg("half", "1-1", &[("depends", &["svc", "lib"])]),
            pkg("none", "1-1", &[]),
            pkg("blind", "1-1", &[("depends", &["svc"])]),
            pkg("svc", "1-1", &[]),
            pkg("lib", "1-1", &[]),
        ],
        vec![("app", BIN), ("half", &[]), ("both", &[]), ("bus-units", UNITS), ("daemon", BIN), ("none", &[]), ("svc", UNITS), ("lib", &["usr/lib/liblib.so"])],
    )]);
    let u = Universe::new(&i, Level::V3);
    let p = Closure::resolve("app", &u, &Prefs::builtin(), &[]);
    assert!(p.ok(), "{:?}", p.refused);
    let mut n = names(&p);
    n.sort();
    assert_eq!(n, ["app", "blind", "both", "daemon", "half", "lib", "none"], "{}", p.render());
    let left: Vec<(&str, Vec<String>)> = p.left_out.iter().map(|l| (l.name.as_str(), l.needed_by.clone())).collect();
    assert_eq!(left, [("svc", vec!["half".to_string(), "blind".to_string()]), ("bus-units", vec!["both".to_string()])]);
}

/// A left-out package that another kept package needs stays in, and that package's second need is met too.
#[test]
fn a_package_another_kept_one_needs_stays_and_a_second_need_is_met_too() {
    // b needs the service package directly too: it is named once with both, and its dependency counts as met.
    // audit is needed by the left-out broker and by the kept tool: it stays.
    let i = idx_files(vec![(
        "core",
        vec![
            pkg("app", "1-1", &[("depends", &["a", "b", "tool"])]),
            pkg("a", "1-1", &[("depends", &["svc"])]),
            pkg("b", "1-1", &[("depends", &["svc>=2"])]),
            pkg("svc", "2-1", &[("depends", &["broker"])]),
            pkg("broker", "1-1", &[("depends", &["audit"])]),
            pkg("tool", "1-1", &[("depends", &["audit"])]),
            pkg("audit", "1-1", &[]),
        ],
        vec![("app", BIN), ("a", BIN), ("b", BIN), ("svc", UNITS), ("broker", BIN), ("tool", BIN), ("audit", BIN)],
    )]);
    let u = Universe::new(&i, Level::V3);
    let p = Closure::resolve("app", &u, &Prefs::builtin(), &[]);
    assert!(p.ok(), "{:?}", p.refused);
    let mut n = names(&p);
    n.sort();
    assert_eq!(n, ["a", "app", "audit", "b", "tool"]);
    let left: Vec<(&str, Vec<String>)> = p.left_out.iter().map(|l| (l.name.as_str(), l.needed_by.clone())).collect();
    assert_eq!(left, [("svc", vec!["a".to_string(), "b".to_string()]), ("broker", vec!["svc".to_string()])]);
}

/// A need met by a provider of only system services counts as met: the plan is not refused and that provider is left out.
#[test]
fn a_provider_that_is_only_services_counts_as_met() {
    // Two providers of `bus`: pacman's first (source order) is only services. As pacman's --assume-installed,
    // the dependency counts as met; the choice stays in the plan beside the note.
    let i = idx_files(vec![
        ("one", vec![pkg("app", "1-1", &[("depends", &["bus"])]), pkg("bus-units", "1-1", &[("provides", &["bus"])])], vec![("app", BIN), ("bus-units", UNITS)]),
        ("two", vec![pkg("bus-daemon", "1-1", &[("provides", &["bus"])])], vec![("bus-daemon", BIN)]),
    ]);
    let u = Universe::new(&i, Level::V3);
    let p = Closure::resolve("app", &u, &Prefs::builtin(), &[]);
    assert!(p.ok(), "{:?}", p.refused);
    assert_eq!(names(&p), ["app"]);
    assert_eq!(p.left_out.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["bus-units"]);
    assert_eq!(p.choices.len(), 1, "{:?}", p.choices);
}

/// A system package asked for as the program or as a Zusatz is refused, and so are kernel parts.
#[test]
fn system_packages_as_the_program_or_a_zusatz_and_kernel_parts_are_refused() {
    let i = idx_files(vec![(
        "core",
        vec![
            pkg("units", "1-1", &[]),
            pkg("app", "1-1", &[("optdepends", &["units: system units", "fw: firmware"]), ("depends", &["mods"])]),
            pkg("fw", "1-1", &[]),
            pkg("mods", "1-1", &[]),
            pkg("ok", "1-1", &[("depends", &["deep"])]),
            pkg("deep", "1-1", &[("depends", &["fw"])]),
        ],
        vec![("units", UNITS), ("app", BIN), ("fw", &["usr/lib/firmware/x.bin", "usr/bin/fwtool"]), ("mods", &["usr/lib/modules/7.1/x.ko", "usr/bin/m"]), ("ok", BIN), ("deep", BIN)],
    )]);
    let u = Universe::new(&i, Level::V3);
    let pr = Prefs::builtin();
    // A system package as the program is refused, by its file list, before anything is downloaded.
    let p = Closure::resolve("units", &u, &pr, &[]);
    assert!(!p.ok() && p.refused[0].1.kind == Kind::Policy, "{:?}", p.refused);
    assert_eq!(p.refused[0].1.text, "Das ist ein Systempaket, kein Programm (besteht nur aus Systemdiensten, Hooks und Systemeinträgen)");
    // Kernel modules or firmware below the top refuse the program (not left out: they are more than services).
    let p = Closure::resolve("app", &u, &pr, &[]);
    assert!(!p.ok(), "{}", p.render());
    assert_eq!(p.refused[0].0, "mods");
    assert!(p.refused[0].1.text.starts_with("gebraucht von app; ein Systempaket (enthält Linux-Kernmodule"), "{:?}", p.refused);
    let p = Closure::resolve("ok", &u, &pr, &[]);
    assert!(!p.ok() && p.refused[0].1.text.contains("enthält Firmware"), "{:?}", p.refused);
    // A Zusatz asked for by name is never left out quietly: a system package there is refused with the reason.
    let i2 = idx_files(vec![(
        "core",
        vec![pkg("units", "1-1", &[]), pkg("app", "1-1", &[("optdepends", &["units: system units"])])],
        vec![("units", UNITS), ("app", BIN)],
    )]);
    let u2 = Universe::new(&i2, Level::V3);
    let p = Closure::resolve_with("app", &["units".into()], &u2, &pr, &[]);
    assert!(!p.ok(), "{}", p.render());
    assert_eq!(p.refused[0].1.text, "Zusatz für app: ein Systempaket (besteht nur aus Systemdiensten, Hooks und Systemeinträgen)");
    // The name rules stay: systemd as the program is refused by name whatever its list says.
    let i3 = idx_files(vec![("core", vec![pkg("systemd", "1-1", &[])], vec![("systemd", BIN)])]);
    let p = Closure::resolve("systemd", &Universe::new(&i3, Level::V3), &pr, &[]);
    assert!(p.refused[0].1.text.starts_with("Das ist ein Systemteil"), "{:?}", p.refused);
}

/// Without the source's file lists nothing is left out, and the plan says why.
#[test]
fn without_file_lists_nothing_is_left_out_and_the_plan_says_why() {
    // A source whose `.files` is not loaded, and a package of another build than its source's list: unknown. The
    // plan keeps them (the check after the download decides) and names the reason once per source.
    let mut i = discord_like();
    i.push(idx(vec![("extra", vec![pkg("other", "1-1", &[])])]).remove(0));
    let u = Universe::new(&i, Level::V3);
    let p = Closure::resolve("app", &u, &Prefs::builtin(), &[]);
    assert!(p.notes.iter().all(|n| !n.contains("kennt der Plan keine Dateiliste")), "every package listed: {:?}", p.notes);
    let plain = idx(vec![("core", discord_like().remove(0).1.pkgs.into_values().collect())]);
    let u = Universe::new(&plain, Level::V3);
    let p = Closure::resolve("app", &u, &Prefs::builtin(), &[]);
    assert!(p.ok() && p.left_out.is_empty(), "{}", p.render());
    assert_eq!(names(&p).len(), 8);
    assert!(p.packages.iter().all(|x| !x.listed));
    assert!(p.notes.iter().any(|n| n == "Für 8 der 8 Pakete kennt der Plan keine Dateiliste (keine Dateilisten); ob eines nur aus Systemdiensten besteht, prüft bitspkg nach dem Laden"), "{:?}", p.notes);
    // A list for another version of the package is no list for this one.
    let mut i = discord_like();
    let core = &mut i[0].1;
    let mut bu = core.pkgs["broker-units"].clone();
    bu.version = "3-2".into();
    core.pkgs.insert("broker-units".into(), bu);
    let u = Universe::new(&i, Level::V3);
    let p = Closure::resolve("app", &u, &Prefs::builtin(), &[]);
    assert!(p.ok() && p.left_out.is_empty(), "{}", p.render());
    assert!(p.notes.iter().any(|n| n.starts_with("Für 1 der 8 Pakete kennt der Plan keine Dateiliste (core: Dateiliste nicht für diese Fassung)")), "{:?}", p.notes);
}

//! The gate's plain and release ktest boot, each split by area into four boots (plan/notes/tests-schneller.md
//! speed-up 4): three boots of named areas and one of every other test, made as the complement of the three, so each
//! test of a kernel is in exactly one boot by construction. A ktest of the quiet phase (an open load row) leaves its
//! boot for a boot of its own at the end. "The whole ktest boot" of a kernel is now these boots together.
use crate::history::NEEDS_EARLIER;
use std::collections::BTreeSet;

pub struct Area {
    pub name: &'static str,
    pub prefixes: &'static [&'static str],
}

/// The areas by their test seconds in the W58 gate (plain / release): gx 232 / 130 s; fs and mm 152 / 55 s, in one
/// boot because history.rs's NEEDS_EARLIER wants fs's tests before mm.compact.restore and mm.migrate.compact; ul, rb
/// and ab 125 / 106 s; the rest about 150 / 100 s (sc, mc, in, sched, sn, us, nw, dr, dp, mcp, so, ab7 and every
/// area still to come).
pub const AREAS: &[Area] = &[
    Area { name: "gx", prefixes: &["gx."] },
    Area { name: "fs-mm", prefixes: &["fs.", "mm."] },
    Area { name: "ul-rb-ab", prefixes: &["ul.", "rb.", "ab."] },
];

/// The boot of every test no area names.
pub const REST: &str = "rest";

/// One boot of a kernel's split: its name (an area, the rest, or `alone-<test>`) and its filter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Split {
    pub name: String,
    pub filter: String,
    /// A boot of the quiet phase.
    pub alone: bool,
}

fn overlap(a: &str, b: &str) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// The boot of a test: its area's index, or `AREAS.len()` for the rest.
fn home(name: &str) -> usize {
    AREAS.iter().position(|a| a.prefixes.iter().any(|p| name.starts_with(p))).unwrap_or(AREAS.len())
}

/// The boots of one kernel, with the ktests of `alone` taken out of their boots into one boot each at the end, and
/// the lines that say what was moved or why a name stays. A name stays where it is when history.rs's NEEDS_EARLIER
/// ties it to the tests before it in its boot, when it would take a whole area with it, or when an earlier alone name
/// already covers it (the kernel's filter takes prefixes).
pub fn boots(alone: &BTreeSet<String>) -> (Vec<Split>, Vec<String>) {
    let mut lines = Vec::new();
    let mut moved: Vec<&str> = Vec::new();
    for n in alone {
        if let Some((later, earlier)) = NEEDS_EARLIER.iter().find(|(l, e)| overlap(n, l) || overlap(n, e)) {
            lines.push(format!("ktest split: {n} stays in its boot: history.rs NEEDS_EARLIER keeps {earlier} before {later} in one boot"));
        } else if AREAS.iter().flat_map(|a| a.prefixes).any(|p| p.starts_with(n.as_str())) {
            lines.push(format!("ktest split: {n} stays in its boot: as a filter it would take a whole area"));
        } else if let Some(m) = moved.iter().find(|m| n.starts_with(**m)) {
            lines.push(format!("ktest split: {n} runs in the alone boot of {m}, whose filter takes it too"));
        } else {
            moved.push(n);
        }
    }
    let out_of = |i: usize| moved.iter().filter(move |n| home(n) == i).map(|n| format!("-{n}"));
    let mut v: Vec<Split> = AREAS
        .iter()
        .enumerate()
        .map(|(i, a)| Split { name: a.name.into(), filter: a.prefixes.iter().map(|p| p.to_string()).chain(out_of(i)).collect::<Vec<_>>().join(","), alone: false })
        .collect();
    let rest = AREAS.iter().flat_map(|a| a.prefixes).map(|p| format!("-{p}")).chain(out_of(AREAS.len()));
    v.push(Split { name: REST.into(), filter: rest.collect::<Vec<_>>().join(","), alone: false });
    for n in moved {
        let from = AREAS.get(home(n)).map_or(REST, |a| a.name);
        lines.push(format!("ktest split: {n} runs alone at the end, out of the boot {from}"));
        let clean: String = n.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        v.push(Split { name: format!("alone-{clean}"), filter: n.to_string(), alone: true });
    }
    (v, lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Vec<String> {
        crate::ktest::known_names(&crate::util::root()).unwrap()
    }

    /// The boot each test of the tree is in; a test in none or in two fails the test with its name.
    fn place(split: &[Split], names: &[String]) -> std::collections::BTreeMap<String, String> {
        let mut at = std::collections::BTreeMap::new();
        for n in names {
            let hits: Vec<&str> = split.iter().filter(|b| ::ktest::matches(&b.filter, n)).map(|b| b.name.as_str()).collect();
            assert_eq!(hits.len(), 1, "{n} is in the boots {hits:?}");
            at.insert(n.clone(), hits[0].to_string());
        }
        at
    }

    /// Every ktest of the tree is in exactly one boot of the split, with and without a set of tests that run alone;
    /// the tests history.rs's NEEDS_EARLIER ties together share a boot; the rest takes the areas no row names (ab7).
    #[test]
    fn every_test_is_in_exactly_one_boot() {
        let names = known();
        assert!(names.len() > 1500, "{} ktests", names.len());
        let (plain, lines) = boots(&BTreeSet::new());
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(plain.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["gx", "fs-mm", "ul-rb-ab", "rest"]);
        assert_eq!(plain[3].filter, "-gx.,-fs.,-mm.,-ul.,-rb.,-ab.");
        let at = place(&plain, &names);
        for (later, earlier) in NEEDS_EARLIER {
            let boots: BTreeSet<&String> = names.iter().filter(|n| n.starts_with(later) || n.starts_with(earlier)).map(|n| &at[n]).collect();
            assert_eq!(boots.len(), 1, "{later} and {earlier}: {boots:?}");
        }
        assert!(names.iter().filter(|n| n.starts_with("ab7.")).all(|n| at[n] == REST));
        // A made-up quiet set: tests of three boots, one NEEDS_EARLIER ties, one an area's prefix, one covered by another.
        let pick = |p: &str| names.iter().find(|n| n.starts_with(p)).unwrap().clone();
        let (gx, sc, fs) = (pick("gx."), pick("sc."), pick("fs."));
        let alone: BTreeSet<String> = [gx.clone(), sc.clone(), fs.clone(), "mm.compact.restore".into(), "rb.".into(), format!("{gx}.more")].into();
        let (split, lines) = boots(&alone);
        let at = place(&split, &names);
        assert_eq!(at[&gx], format!("alone-{}", gx.replace('.', "_")));
        assert_eq!(at[&sc], format!("alone-{}", sc.replace('.', "_")));
        assert_eq!((at[&fs].as_str(), at["mm.compact.restore"].as_str()), ("fs-mm", "fs-mm"));
        assert_eq!(split.iter().filter(|b| b.alone).count(), 2);
        assert!(lines.contains(&format!("ktest split: {fs} stays in its boot: history.rs NEEDS_EARLIER keeps fs. before mm.compact.restore in one boot")), "{lines:?}");
        assert!(lines.contains(&"ktest split: rb. stays in its boot: as a filter it would take a whole area".to_string()), "{lines:?}");
        assert!(lines.contains(&format!("ktest split: {gx}.more runs in the alone boot of {gx}, whose filter takes it too")), "{lines:?}");
        assert!(lines.contains(&format!("ktest split: {sc} runs alone at the end, out of the boot {REST}")), "{lines:?}");
    }

    /// The boots' names are unique and are image names (letters, digits, - and _).
    #[test]
    fn the_names_are_unique_image_names() {
        let alone: BTreeSet<String> = ["sc.x.y_z".to_string(), "gx.a".to_string()].into();
        let (split, _) = boots(&alone);
        let names: BTreeSet<String> = split.iter().map(|b| format!("ktest-release-{}", b.name)).collect();
        assert_eq!(names.len(), split.len());
        for n in &names {
            crate::image::safe_name(n).unwrap();
        }
    }
}

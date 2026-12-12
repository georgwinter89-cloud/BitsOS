//! The test register and the result records (plan/notes/tests-schneller.md, "Test register concept"):
//! one identity per test (`id`), the register made from the sources and the gate's listings (`register`, shown by
//! `cargo xtask tests list`), its lints (`lint`, the gate step "test register"), one record per test per run
//! (`record`, written by the runners) and the views from many runs' records (`views`).
pub mod doc;
pub mod hostrun;
pub mod id;
pub mod json;
pub mod ktestrec;
pub mod libtest;
pub mod lint;
pub mod list;
pub mod marks;
pub mod owner;
pub mod prune;
pub mod record;
pub mod register;
pub mod runs;
pub mod scan_host;
pub mod scan_ktest;
pub mod views;

use crate::util::*;
use std::path::Path;

pub const USAGE: &str = "cargo xtask tests list | lint | baseline | slow [--results DIR]... | boots [--results DIR]... | alone [--results DIR]...";

/// The gate step "test register": the register (its JSON lines written), its counts, and the two lints.
pub fn lint_step(root: &Path) -> Result<(), String> {
    let reg = register::build(root)?;
    let file = list::write_json(root, &reg)?;
    for l in list::counts(&reg) {
        println!("{l}");
    }
    println!("test register: {} (cargo xtask tests list shows it as a table)", file.display());
    let p = root.join(lint::BASELINE);
    let baseline = lint::parse(&read_or_absent(&p)?.unwrap_or_default())?;
    let base = lint::base_rows(root)?;
    if base.is_none() {
        println!("test register: {} is new against main: no row can have grown", lint::BASELINE);
    }
    let mut red = lint::lint(&reg, &baseline, base.as_ref());
    // plan/KNOWN-REDS.md's rows name tests of this register (a row of a deleted test is red here).
    red.extend(crate::reds::lint_rows(root, &reg.entries.iter().map(|e| e.id.to_string()).collect()));
    for r in &red {
        println!("test register: RED {r}");
    }
    if red.is_empty() {
        println!("test register: ok ({} baseline rows)", baseline.len());
        Ok(())
    } else {
        Err(format!("{} problem(s) in the register", red.len()))
    }
}

pub fn cmd_tests(root: &Path, mut a: Args) -> Result<(), String> {
    let results = a.values("--results")?;
    let pos = a.positionals()?;
    let sub = pos.first().map(String::as_str).ok_or(USAGE)?;
    if pos.len() > 1 {
        return Err(format!("one sub-command: {USAGE}"));
    }
    if !results.is_empty() && !matches!(sub, "slow" | "boots" | "alone") {
        return Err(format!("tests {sub} reads no records: {USAGE}"));
    }
    match sub {
        "list" => {
            let mut reg = register::build(root)?;
            reg.entries.sort_by(|a, b| a.id.cmp(&b.id));
            for e in &reg.entries {
                println!("{}", list::table_line(e));
            }
            for l in list::counts(&reg) {
                println!("{l}");
            }
            println!("tests list: JSON lines in {}", list::write_json(root, &reg)?.display());
            Ok(())
        }
        "lint" => lint_step(root),
        "baseline" => lint::write_baseline(root, &register::build(root)?),
        "slow" | "boots" | "alone" => {
            let recs = views::read(&views::dirs(root, results))?;
            match sub {
                "slow" => views::print_slow(&recs),
                "boots" => views::print_boots(&recs),
                _ => views::print_alone(&recs),
            }
            Ok(())
        }
        other => Err(format!("tests {other}: {USAGE}")),
    }
}

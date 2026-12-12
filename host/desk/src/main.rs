//! `desk second-run <gate-commit> <head>` (run by host/desk/second-run.sh in the repository's checkout): whether the
//! fixes after a gate changed product code, so that a second full run is due (DECISIONS "Wave 53 without its full
//! gate"). Exit 0: not due; 10: due; 2: cannot say (an unknown commit, a gate commit that is not below the head, a
//! git error).
#![forbid(unsafe_code)]

mod git;
mod hunks;
mod lexer;
mod paths;
mod regions;
mod verdict;

use verdict::Kind;

/// At most this many files are named per kind; the counts are always whole.
const LIST: usize = 40;

fn short(c: &str) -> &str {
    &c[..c.len().min(10)]
}

fn second_run(base: &str, head: &str) -> Result<u8, String> {
    let Some(b) = git::commit(base)? else { return Err(format!("{base:?} names no commit in this repository")) };
    let Some(h) = git::commit(head)? else { return Err(format!("{head:?} names no commit in this repository")) };
    if !git::is_ancestor(&b, &h)? {
        return Err(format!("the gate commit {} is not an ancestor of {}: the fixes cannot be told apart", short(&b), short(&h)));
    }
    let (files, counts) = verdict::judge(&b, &h)?;
    println!("second-run: gate commit {} -> head {}: {} file(s) changed", short(&b), short(&h), files.len());
    let groups: [(&str, fn(&Kind) -> bool); 5] = [
        ("product", |k| matches!(k, Kind::Product(_))),
        ("test", |k| *k == Kind::Test),
        ("comments only", |k| *k == Kind::Comments),
        ("docs", |k| *k == Kind::Docs),
        ("desk tools", |k| *k == Kind::Desk),
    ];
    let mut product = 0;
    for (name, pick) in groups {
        let of: Vec<_> = files.iter().filter(|(_, k)| pick(k)).collect();
        if name == "product" {
            product = of.len();
        }
        for (path, k) in of.iter().take(LIST) {
            match k {
                Kind::Product(why) => println!("second-run: {name}: {path} ({why})"),
                _ => println!("second-run: {name}: {path}"),
            }
        }
        if of.len() > LIST {
            println!("second-run: {name}: ... and {} more", of.len() - LIST);
        }
    }
    let (ht, kt, sc) = (&counts.host_tests, &counts.ktests, &counts.scenarios);
    println!(
        "second-run: tests added/removed: #[test] +{}/-{}, ktest! +{}/-{}, scenario scripts +{}/-{}",
        ht.added, ht.removed, kt.added, kt.removed, sc.added, sc.removed
    );
    if product > 0 {
        println!("second-run: verdict: SECOND FULL RUN DUE: the fixes after the gate changed product code in {product} file(s)");
        Ok(10)
    } else {
        println!("second-run: verdict: no second full run: the fixes changed only tests, comments, documents or desk tools; run the changed tests alone");
        Ok(0)
    }
}

fn main() -> std::process::ExitCode {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let code = match a.as_slice() {
        [cmd, base, head] if cmd == "second-run" => second_run(base, head).unwrap_or_else(|e| {
            println!("second-run: cannot say: {e}");
            2
        }),
        _ => {
            eprintln!("usage: desk second-run <gate-commit> <head>");
            2
        }
    };
    std::process::ExitCode::from(code)
}

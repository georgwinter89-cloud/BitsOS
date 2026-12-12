//! Host tests of plan/KNOWN-REDS.md's table.
use super::*;

const ROW: &str = "| `ktest:dp.fbdev.shot` | the holder drew only * frames \\| shots | load | DP | 2026-11-24 | 2026-11-25 | 2 | 3 | 1 | 0 | W60 | open |";
const WATCH: &str = "| `scenario:bt/50-stick` | * | environment | desk | - | - | 0 | 0 | 0 | 0 | - | watch |";

fn file(rows: &[&str], counted: &str) -> String {
    format!("# Known reds\n\nRules stay | as they are.\n\n{HEADER}\n{RULE}\n{}\n\nCounted through: {counted}\n\n## Notes\n\n- prose\n", rows.join("\n"))
}

/// A row with every column reads, `\|` in its pattern included, and the file renders back to its own text.
#[test]
fn a_row_reads_and_the_file_renders_back() {
    let text = file(&[ROW, WATCH], "2026-11-26-200000-gate-1");
    let t = parse(&text).unwrap();
    let r = &t.rows[0];
    assert_eq!(r.test.to_string(), "ktest:dp.fbdev.shot");
    assert_eq!(r.pattern, "the holder drew only * frames | shots");
    assert_eq!((r.class, r.owner.as_str(), r.first.as_deref(), r.last.as_deref()), (Class::Load, "dp", Some("2026-11-24"), Some("2026-11-25")));
    assert_eq!((r.red_in_gate, r.green_alone, r.beside_load, r.green_gates, r.due, r.state), (2, 3, 1, 0, Some(60), State::Open));
    assert_eq!((t.rows[1].state, t.rows[1].owner.as_str(), t.rows[1].first.as_deref()), (State::Watch, "desk", None));
    assert_eq!(t.counted.as_deref(), Some("2026-11-26-200000-gate-1"));
    assert_eq!(render(&t, &text).unwrap(), text);
    let mut t2 = t.clone();
    t2.rows[0].green_alone = 4;
    t2.counted = None;
    let again = render(&t2, &text).unwrap();
    assert!(again.contains("| 2 | 4 | 1 | 0 | W60 | open |") && again.contains("Counted through: none") && again.ends_with("- prose\n"));
    assert_eq!(parse(&again).unwrap(), t2);
    assert_eq!(parse(&file(&[], "none")).unwrap().rows.len(), 0);
}

/// A bad class, state, owner, date, identity, count or due wave each names its line; so do a row twice, a row not
/// in the written form, and an open row without dates or due wave.
#[test]
fn every_bad_cell_names_its_line() {
    let bad = |from: &str, to: &str| {
        let row = ROW.replace(from, to);
        assert_ne!(row, ROW, "{from}");
        parse(&file(&[WATCH, &row], "none")).unwrap_err()
    };
    let line = format!("{FILE}:8:");
    for (from, to, why) in [
        ("| load |", "| flaky |", "class"),
        ("| open |", "| fixed |", "state"),
        ("| DP |", "| XY |", "owner"),
        ("2026-11-24", "24.11.2026", "date"),
        ("2026-11-25", "2026-13-01", "date"),
        ("`ktest:dp.fbdev.shot`", "`dp.fbdev.shot`", "test identity"),
        ("`ktest:dp.fbdev.shot`", "ktest:dp.fbdev.shot", "backticks"),
        ("| 2 | 3 |", "| two | 3 |", "red in gate"),
        ("| W60 |", "| 60 |", "due"),
        ("| W60 |", "| - |", "due wave"),
        ("| 2026-11-24 |", "| - |", "dates"),
        ("| 2026-11-24 | 2026-11-25 |", "| 2026-11-26 | 2026-11-25 |", "first seen after"),
        ("| 3 | 1 |", "| 1 | 3 |", "beside load"),
        ("| load |", "|  load |", "written"),
        ("| W60 | open |", "| W60 |", "cells"),
    ] {
        let e = bad(from, to);
        assert!(e.starts_with(&line) && e.contains(why), "{from} -> {to}: {e}");
    }
    let twice = parse(&file(&[ROW, ROW], "none")).unwrap_err();
    assert!(twice.contains(":8:") && twice.contains("a second row"), "{twice}");
    // Another pattern of the same test is another row.
    assert_eq!(parse(&file(&[ROW, &ROW.replace("drew only", "drew")], "none")).unwrap().rows.len(), 2);
}

/// The table's frame: one header with its rule line, and the counted line right under the table.
#[test]
fn the_tables_frame_is_strict() {
    let no_counted = format!("{HEADER}\n{RULE}\n{ROW}\n\n## Notes\n");
    assert!(parse(&no_counted).unwrap_err().contains("Counted through"));
    assert!(parse(&file(&[ROW], "two words")).unwrap_err().contains("Counted through"));
    assert!(parse(&format!("{HEADER}\n|--|\n")).unwrap_err().contains("rule line"));
    assert!(parse("no table").unwrap_err().contains("no table header"));
    let two = format!("{}\n{HEADER}\n{RULE}\n", file(&[ROW], "none"));
    assert!(parse(&two).unwrap_err().contains("second table header"));
}

/// The repo's own file reads and renders back, and its rows carry the old table's six reds (seven rows: one test has
/// two causes), the three rows wave 59 added (mm/60-reclaim, rb/56-update, ctxd's kill9 race), the two wave 60 added
/// (waiter_first's scanner, assist's serve_v2 chats), the two wave 61 added (dr/20 and dr/30 on a host with the RX
/// 9070 XT), the three wave 61's gate added (gx/10-boot, rb/10-klog-config, vs/30-snapshots), the rows the gates of
/// wave 62 added, the two wave 63's gate added (mm.paging.unmap_4g_under_load, gx/10-boot's hang), the five load
/// rows wave 65's MA proved by C1 (vs/60, vs/70, sn/20-alsa, sn/20-hda-reload, sn/70), the rows wave 65 MA's
/// third run added and MR left (fs/51-data-reload, pk/50's second cause; wave 67's TC took cl/30-assist and the
/// YouTube TV client's rows out), the desk's
/// pc/85-gp-start row after wave 65's gate, the eight rows wave 66's gate added (the JPEG thumbnail, mm.compact.restore's
/// new message, pc/50 and pc.msi.msix, wn/05 and wn/50's missing Wine driver; nv/41 and rb/20 went with the repair's
/// RK), mm.migrate.compact from wave 66's gate on main, fs.ext4.forget_many from wave 67's gate (3610c2882),
/// bitsmusik's the_protocol after wave 68 (c037e1582), less fs/51 and pk/50's settings row that wave 69's DF and AP
/// fixed, plus mm.migrate.waiter_all's load row from wave 69's gate (45 open in all), and the watch list's fifteen
/// tests (wave 66's gate dropped assist's tool-gone test; wave 67's integration watches fs/55-jam's OOM kills).
#[test]
fn the_repos_file_reads_and_renders_back() {
    let text = std::fs::read_to_string(crate::util::root().join(FILE)).unwrap();
    let t = parse(&text).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(render(&t, &text).unwrap(), text);
    let open = t.rows.iter().filter(|r| r.state == State::Open).count();
    let watch = t.rows.iter().filter(|r| r.state == State::Watch).count();
    assert_eq!((open, watch), (48, 15));
    assert!(t.rows.iter().filter(|r| r.state.is_open()).all(|r| r.due.is_some()));
}

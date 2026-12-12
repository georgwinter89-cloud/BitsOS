//! The trash (PLAN K6) on disk as the kernel writes it (eins-c.md §2), made by the test: listing, restoring (never
//! over something), emptying only after the desktop's yes and never from the assistant's tree. There is no
//! `/dev/bitsos/papierkorb` on the host, so bits moves the names itself (the node's way: fs/60-papierkorb).

use std::path::Path;

use serde_json::json;

use crate::common::{World, keys};

fn entry(w: &World, id: &str, original: &Path, time: u64, body: &str) {
    entry_by(w, id, original, time, body, json!({"command": "rm", "chat": "c1"}));
}

/// An entry whose record names who removed it with `by` (the record's `command` and `chat`, either may be missing).
fn entry_by(w: &World, id: &str, original: &Path, time: u64, body: &str, by: serde_json::Value) {
    let fs = w.dir.join("mnt");
    let d = fs.join(".papierkorb").join(id);
    let content = d.join("files").join(original.strip_prefix(&fs).unwrap());
    std::fs::create_dir_all(content.parent().unwrap()).unwrap();
    std::fs::write(&content, body).unwrap();
    let mut rec = json!({"v": 1, "id": id, "fs": fs, "path": original, "what": "unlink", "time": time, "pid": 42, "tree": 1});
    for (k, v) in by.as_object().unwrap() {
        rec[k] = v.clone();
    }
    std::fs::write(d.join("record.json"), rec.to_string()).unwrap();
}

fn with_answer(name: &str, answer: &'static str) -> World {
    let w = World::new(name);
    w.comp(move |l| if l.starts_with("bits-frage ") { "frage 2 120".into() } else if l == "bits-antwort 2" { answer.into() } else { "error: ?".into() });
    std::fs::create_dir_all(w.dir.join("mnt/home")).unwrap();
    w
}

#[test]
fn listing_and_restoring() {
    let w = with_answer("trash-list", "ja");
    let a = w.dir.join("mnt/home/brief.txt");
    entry(&w, "t1", &a, 100, "Lieber Georg");
    entry(&w, "t2", &w.dir.join("mnt/home/alt.txt"), 200, "x");
    let (code, v) = w.json(&["papierkorb", "liste"]);
    assert_eq!(code, 0);
    assert_eq!(keys(&v), ["bytes", "entries", "ok"]);
    assert_eq!(keys(&v["entries"][0]), ["bytes", "chat", "command", "id", "kind", "mount", "original", "pid", "time"]);
    assert_eq!(v["entries"][0]["id"], "t2", "newest first");
    assert_eq!(v["bytes"], 13);
    assert_eq!(w.json(&["papierkorb", "zurueck", "t1"]), (0, json!({"ok": true, "id": "t1", "restored": a})));
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "Lieber Georg");
    entry(&w, "t3", &a, 300, "zweite");
    let (code, v) = w.json(&["papierkorb", "zurueck", "t3"]);
    assert_eq!(code, 1, "never over a file that is there: {v}");
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "Lieber Georg");
    let other = w.dir.join("mnt/home/brief-2.txt");
    assert_eq!(w.json(&["papierkorb", "zurueck", "t3", "--nach", other.to_str().unwrap()]).0, 0);
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "zweite");
    assert_eq!(w.json(&["papierkorb", "zurueck", "t9"]).0, 1);
}

/// 41: a target that cannot be looked at (below a file: ENOTDIR, as root too) is refused with the error, the
/// entry stays in the trash and nothing is made; only a target that is not there is free.
#[test]
fn a_target_that_cannot_be_looked_at_is_refused() {
    let w = with_answer("trash-look", "ja");
    entry(&w, "t1", &w.dir.join("mnt/home/brief.txt"), 100, "Lieber Georg");
    let file = w.dir.join("mnt/home/plain");
    std::fs::write(&file, "x").unwrap();
    let to = file.join("brief.txt");
    let (code, v) = w.json(&["papierkorb", "zurueck", "t1", "--nach", to.to_str().unwrap()]);
    assert_eq!(code, 1, "{v}");
    let msg = v.to_string();
    assert!(msg.contains("lässt sich nicht ansehen") && msg.contains("Nichts verschoben"), "{msg}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "x");
    assert!(w.dir.join("mnt/.papierkorb/t1/files/home/brief.txt").is_file(), "the entry stays in the trash");
    let free = w.dir.join("mnt/home/neu/brief.txt");
    assert_eq!(w.json(&["papierkorb", "zurueck", "t1", "--nach", free.to_str().unwrap()]).0, 0);
    assert_eq!(std::fs::read_to_string(&free).unwrap(), "Lieber Georg");
}

#[test]
fn emptying_is_georgs_alone() {
    let w = with_answer("trash-empty", "ja");
    entry(&w, "t1", &w.dir.join("mnt/home/a"), 1, "aaaa");
    let (code, v) = w.tree(&["papierkorb", "leeren"]);
    assert_eq!((code, v["error"].as_str()), (5, Some("refused")));
    assert!(World::sent(&w.ctl).is_empty(), "the tree does not even ask");
    assert!(w.dir.join("mnt/.papierkorb/t1").is_dir());
    assert_eq!(w.json(&["papierkorb", "leeren"]), (0, json!({"ok": true, "removed": 1, "bytes": 4})));
    assert_eq!(World::sent(&w.ctl).first().map(String::as_str), Some("bits-frage leeren 1 4"));
    assert!(!w.dir.join("mnt/.papierkorb/t1").exists());
    let w = with_answer("trash-no", "nein");
    entry(&w, "t1", &w.dir.join("mnt/home/a"), 1, "aaaa");
    assert_eq!(w.json(&["papierkorb", "leeren", "t1"]).0, 5);
    assert!(w.dir.join("mnt/.papierkorb/t1").is_dir(), "a no keeps everything");
}

/// A record that is no JSON: the entry is left out of the list as before, and bits says so on stderr (B6).
#[test]
fn a_broken_record_is_left_out_and_reported() {
    let w = with_answer("trash-broken", "ja");
    entry(&w, "t1", &w.dir.join("mnt/home/a.txt"), 100, "a");
    entry(&w, "t2", &w.dir.join("mnt/home/b.txt"), 200, "b");
    std::fs::write(w.dir.join("mnt/.papierkorb/t2/record.json"), "{kein json").unwrap();
    let o = w.run_env(&["--json", "papierkorb", "liste"], &[], None);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["entries"].as_array().map(|e| e.iter().map(|e| e["id"].clone()).collect::<Vec<_>>()), Some(vec![json!("t1")]));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("bits record.bad path=") && err.contains("t2/record.json"), "stderr: {err}");
}

/// Georg 28.11.: the plain list (what the file view's Papierkorb place and the assistant's chat show) names who
/// removed each entry: the assistant with its chat and command, the file view, another program, a record without
/// a command, and the assistant's chat without one; the sum stays the last line.
#[test]
fn the_plain_list_names_who_removed_each_entry() {
    let w = with_answer("trash-who", "ja");
    entry(&w, "t1", &w.dir.join("mnt/home/a.txt"), 100, "aa");
    entry_by(&w, "t2", &w.dir.join("mnt/home/b.txt"), 200, "b", json!({"command": "Dateiansicht"}));
    entry_by(&w, "t3", &w.dir.join("mnt/home/c.txt"), 300, "c", json!({"command": "python3"}));
    entry_by(&w, "t4", &w.dir.join("mnt/home/d.txt"), 400, "d", json!({}));
    entry_by(&w, "t5", &w.dir.join("mnt/home/e.txt"), 500, "e", json!({"chat": "c2"}));
    let o = w.run_env(&["papierkorb", "liste"], &[], None);
    assert!(o.status.success(), "{o:?}");
    let text = String::from_utf8(o.stdout).unwrap();
    let home = w.dir.join("mnt/home");
    let h = home.display();
    let want = format!(
        "t5  {h}/e.txt  1 Bytes  entfernt von Assistent (c2)\n\
         t4  {h}/d.txt  1 Bytes  entfernt von unbekannt\n\
         t3  {h}/c.txt  1 Bytes  entfernt von python3\n\
         t2  {h}/b.txt  1 Bytes  entfernt von Dateiansicht\n\
         t1  {h}/a.txt  2 Bytes  entfernt von Assistent (c1, rm)\n\
         5 Einträge, 6 Bytes\n"
    );
    assert_eq!(text, want);
}

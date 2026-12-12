//! The three FileChooser methods end to end on the host: what reaches the dialog for each option, what comes
//! back to the program, and every refusal with xdg-desktop-portal 1.20's error name and words.

mod common;
use common::*;
use serde_json::json;
use zbus::Variant;

fn opts<'a>(pairs: Vec<(&'static str, Variant<'a>)>) -> Opts<'a> {
    pairs.into_iter().collect()
}

fn filters() -> Vec<(String, Vec<(u32, String)>)> {
    vec![("Bilder".into(), vec![(0, "*.png".into()), (1, "image/jpeg".into())]), ("Text".into(), vec![(0, "*.txt".into())])]
}

fn choices() -> Vec<(String, String, Vec<(String, String)>, String)> {
    vec![
        ("encoding".into(), "Kodierung".into(), vec![("utf8".into(), "Unicode (UTF-8)".into()), ("latin15".into(), "Westlich".into())], "latin15".into()),
        ("reencode".into(), "Neu kodieren".into(), vec![], "false".into()),
    ]
}

/// OpenFile hands every option it knows to the dialog as the line names them, and the chosen URIs back unchanged.
#[test]
fn open_file_carries_every_option_and_the_answer() {
    let rig = Rig::new(&[r#"json:{"response":0,"uris":["file:///data/home/1000/Bilder/a%20b%FF.png","file:///tmp/c.txt"],"choices":[["encoding","utf8"],["reencode","true"]],"current_filter":["Text",[[0,"*.txt"]]]}"#]);
    block(async {
        let c = rig.conn().await;
        let mut s = responses(&c).await;
        let o = opts(vec![
            ("handle_token", Variant::from("open1")),
            ("accept_label", Variant::from("_Öffnen")),
            ("modal", Variant::from(false)),
            ("multiple", Variant::from(true)),
            ("directory", Variant::from(false)),
            ("filters", Variant::from(filters())),
            ("current_filter", Variant::from(filters()[1].clone())),
            ("choices", Variant::from(choices())),
            ("current_folder", Variant::from(b"/data/home/1000/\xff\0".to_vec())),
        ]);
        let h = ask(&c, "OpenFile", "wayland:abc", o).await.expect("a handle");
        let me = c.unique_name().unwrap().trim_start_matches(':').replace('.', "_");
        assert_eq!(h, format!("{PATH}/request/{me}/open1"));
        let r = rig.fake.request();
        assert_eq!(r["v"], 1);
        assert_eq!(r["method"], "open_file");
        assert_eq!(r["parent_window"], "wayland:abc");
        assert_eq!(r["title"], "Titel");
        assert_eq!(r["caller"]["uid"], json!(rustix::process::getuid().as_raw()));
        assert_eq!(r["caller"]["pid"], json!(std::process::id()), "the caller's pid from the bus");
        assert_eq!(r["caller"]["sender"], json!(c.unique_name().unwrap().as_str()));
        let o = &r["options"];
        assert_eq!(o["accept_label"], "_Öffnen");
        assert_eq!((o["modal"].clone(), o["multiple"].clone(), o["directory"].clone()), (json!(false), json!(true), json!(false)));
        assert_eq!(o["filters"], json!([["Bilder", [[0, "*.png"], [1, "image/jpeg"]]], ["Text", [[0, "*.txt"]]]]));
        assert_eq!(o["current_filter"], json!(["Text", [[0, "*.txt"]]]));
        assert_eq!(o["choices"], json!([["encoding", "Kodierung", [["utf8", "Unicode (UTF-8)"], ["latin15", "Westlich"]], "latin15"], ["reencode", "Neu kodieren", [], "false"]]));
        let mut folder = b"/data/home/1000/".to_vec();
        folder.push(0xff);
        assert_eq!(o["current_folder"], json!(folder), "the folder's bytes without the NUL, the one that is no UTF-8 whole");
        assert!(o.get("handle_token").is_none(), "the token is the Request's, not the dialog's");
        let (path, code, res) = response(&mut s).await;
        assert_eq!((path.as_str(), code), (h.as_str(), 0));
        assert_eq!(uris(&res), ["file:///data/home/1000/Bilder/a%20b%FF.png", "file:///tmp/c.txt"]);
        let ch = Vec::<(String, String)>::try_from(res["choices"].try_clone().unwrap()).unwrap();
        assert_eq!(ch, [("encoding".to_string(), "utf8".to_string()), ("reencode".into(), "true".into())]);
        let f = <(String, Vec<(u32, String)>)>::try_from(res["current_filter"].try_clone().unwrap()).unwrap();
        assert_eq!(f, ("Text".to_string(), vec![(0, "*.txt".to_string())]));
    });
}

/// SaveFile carries the name, the folder and the current file; SaveFiles the folder and each name as bytes.
#[test]
fn save_file_and_save_files_carry_their_names() {
    let rig = Rig::new(&[r#"json:{"response":0,"uris":["file:///data/Brief.odt"]}"#, r#"json:{"response":0,"uris":["file:///d/a","file:///d/b%FF"]}"#]);
    block(async {
        let c = rig.conn().await;
        let mut s = responses(&c).await;
        let o = opts(vec![
            ("current_name", Variant::from("Brief.odt")),
            ("current_folder", Variant::from(b"/data\0".to_vec())),
            ("current_file", Variant::from(b"/data/Brief.odt\0".to_vec())),
            ("filters", Variant::from(filters())),
            ("choices", Variant::from(choices())),
        ]);
        let h = ask(&c, "SaveFile", "", o).await.expect("SaveFile's handle");
        assert!(h.ends_with("/t"), "no handle_token: the token is t ({h})");
        let r = rig.fake.request();
        assert_eq!(r["method"], "save_file");
        assert_eq!(r["options"]["current_name"], "Brief.odt");
        assert_eq!(r["options"]["current_file"], json!(b"/data/Brief.odt".to_vec()));
        assert_eq!(r["options"]["current_folder"], json!(b"/data".to_vec()));
        let (_, code, res) = response(&mut s).await;
        assert_eq!((code, uris(&res)), (0, vec!["file:///data/Brief.odt".to_string()]));
        assert!(!res.contains_key("choices") && !res.contains_key("current_filter"), "the dialog gave none: none to the program (1.20)");
        let files = vec![b"a\0".to_vec(), b"b\xff\0".to_vec()];
        let o = opts(vec![("files", Variant::from(files)), ("current_folder", Variant::from(b"/d\0".to_vec())), ("current_name", Variant::from("x"))]);
        ask(&c, "SaveFiles", "", o).await.expect("SaveFiles's handle");
        let r = rig.fake.request();
        assert_eq!(r["method"], "save_files");
        assert_eq!(r["options"]["files"], json!([b"a".to_vec(), b"b\xff".to_vec()]));
        let (_, code, res) = response(&mut s).await;
        assert_eq!((code, uris(&res)), (0, vec!["file:///d/a".to_string(), "file:///d/b%FF".to_string()]));
    });
}

/// A cancel is response 1 and a dialog that ended otherwise response 2, each with an empty uris list (as 1.20).
#[test]
fn cancel_and_other_ends_are_one_and_two() {
    let rig = Rig::new(&[r#"json:{"response":1}"#, r#"json:{"response":2,"reason":"Kein Fenster des Programms gefunden"}"#, "json:{\"response\":7}", "vanish"]);
    block(async {
        let c = rig.conn().await;
        let mut s = responses(&c).await;
        for want in [1u32, 2, 2, 2] {
            ask(&c, "OpenFile", "", Opts::new()).await.expect("a handle");
            rig.fake.request();
            let (_, code, res) = response(&mut s).await;
            assert_eq!(code, want);
            assert!(uris(&res).is_empty());
        }
    });
}

/// A URI the dialog answered that is not file:// never reaches the program: the whole answer is a fault of the
/// dialog (response 2, no URIs), and is said. A trimmed list would hide it and shift SaveFiles' names.
#[test]
fn only_file_uris_reach_the_program() {
    let rig = Rig::new(&[r#"json:{"response":0,"uris":["https://x/y","file:///a"]}"#]);
    block(async {
        let c = rig.conn().await;
        let mut s = responses(&c).await;
        ask(&c, "OpenFile", "", Opts::new()).await.unwrap();
        rig.fake.request();
        let (_, code, res) = response(&mut s).await;
        assert_eq!((code, uris(&res)), (2, Vec::<String>::new()));
        assert!(!res.contains_key("choices") && !res.contains_key("current_filter"));
    });
    wait_for("the dropped uri said", || rig.events.next("portald's events").contains("answer.not_file"));
}

fn refused(c: &zbus::Connection, method: &'static str, o: Opts<'static>) -> (String, String) {
    block(ask(c, method, "", o)).expect_err("refused")
}

/// Each option with the wrong type, a key the method does not know and every validator answer InvalidArgument.
#[test]
fn wrong_options_are_refused_with_the_portals_words() {
    let rig = Rig::new(&["hang"]);
    let c = block(rig.conn());
    let inv = "org.freedesktop.portal.Error.InvalidArgument";
    let typed: Vec<(&str, &'static str, Variant<'static>)> = vec![
        ("OpenFile", "accept_label", Variant::from(1u32)),
        ("OpenFile", "modal", Variant::from("yes")),
        ("OpenFile", "multiple", Variant::from(1u32)),
        ("OpenFile", "directory", Variant::from("x")),
        ("OpenFile", "filters", Variant::from(vec!["a"])),
        ("OpenFile", "current_filter", Variant::from("a")),
        ("OpenFile", "choices", Variant::from(vec![("a", "b")])),
        ("OpenFile", "current_folder", Variant::from("/tmp")),
        ("OpenFile", "handle_token", Variant::from(true)),
        ("SaveFile", "current_name", Variant::from(b"x".to_vec())),
        ("SaveFile", "current_file", Variant::from("/tmp/x")),
        ("SaveFiles", "files", Variant::from(vec!["a"])),
    ];
    for (m, key, v) in typed {
        let (n, t) = refused(&c, m, opts(vec![(key, v)]));
        assert_eq!(n, inv, "{m} {key}: {t}");
        assert!(t.starts_with("Expected type '") && t.contains(&format!("for option '{key}', got '")), "{m} {key}: {t}");
    }
    for (m, key) in [("OpenFile", "current_name"), ("OpenFile", "current_file"), ("OpenFile", "files"), ("SaveFile", "multiple"), ("SaveFile", "directory"), ("SaveFile", "files"), ("SaveFiles", "filters"), ("SaveFiles", "current_filter"), ("SaveFiles", "current_file"), ("OpenFile", "whatever")] {
        let (n, t) = refused(&c, m, opts(vec![(key, Variant::from(true))]));
        assert_eq!((n.as_str(), t), (inv, format!("Unknown option '{key}' for {m}")), "an unknown key is refused, never dropped");
    }
    let bad_filters: Vec<(Vec<(&str, Vec<(u32, &str)>)>, &str)> = vec![
        (vec![("", vec![(0, "*.a")])], "invalid filter: name is empty"),
        (vec![("A", vec![])], "invalid filter: no filters"),
        (vec![("A", vec![(0, "")])], "invalid filter: invalid glob pattern"),
        (vec![("A", vec![(1, "")])], "invalid filter: invalid content type"),
        (vec![("A", vec![(2, "x")])], "invalid filter: invalid filter type: 2"),
    ];
    for (f, want) in bad_filters {
        let (_, t) = refused(&c, "OpenFile", opts(vec![("filters", Variant::from(f))]));
        assert_eq!(t, want);
    }
    let (_, t) = refused(&c, "SaveFile", opts(vec![("filters", Variant::from(filters())), ("current_filter", Variant::from(("Andere", vec![(0u32, "*.x")])))]));
    assert_eq!(t, "current_filter, if specified, must be present in filters list if list is nonempty");
    let bad_choices: Vec<((&str, &str, Vec<(&str, &str)>, &str), &str)> = vec![
        (("", "L", vec![], ""), "invalid choice: id is empty"),
        (("i", "", vec![], ""), "invalid choice: label is empty"),
        (("i", "L", vec![], "maybe"), "invalid choice: bad current option: maybe"),
        (("i", "L", vec![("", "x")], ""), "invalid choice: option id is empty"),
        (("i", "L", vec![("a", "")], ""), "invalid choice: option label is empty"),
        (("i", "L", vec![("a", "A")], "b"), "invalid choice: bad current option: b"),
    ];
    for (ch, want) in bad_choices {
        let (_, t) = refused(&c, "SaveFiles", opts(vec![("choices", Variant::from(vec![ch]))]));
        assert_eq!(t, want);
    }
    let (_, t) = refused(&c, "OpenFile", opts(vec![("handle_token", Variant::from("a-b"))]));
    assert!(t.contains("no valid object path element"), "{t}");
    let (_, t) = refused(&c, "OpenFile", opts(vec![("current_folder", Variant::from(b"/a\0b\0".to_vec()))]));
    assert!(t.contains("NUL byte inside"), "{t}");
    // A current_filter alone (no filters) is applied as it is (1.20), and nothing refused reached the dialog.
    block(ask(&c, "OpenFile", "", opts(vec![("current_filter", Variant::from(("Alle", vec![(0u32, "*")])))]))).expect("a lone current_filter is fine");
    let r = rig.fake.request();
    assert_eq!(r["options"]["current_filter"], json!(["Alle", [[0, "*"]]]));
    assert!(rig.fake.quiet(std::time::Duration::from_millis(200)).is_none(), "no refused call reached the dialog");
}

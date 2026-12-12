//! Version 6 of the helper contract: a program's question (`assist --once` with a form, pictures or a role) reaches a
//! helper that says `request = 6` with `schema`, every picture as `images` and `keep: false`; an older helper gets the
//! form in words and one picture, and a question whose pictures it cannot take ends before it is started. Helper
//! scripts written here, a real engine and a real settingsd; no real provider.

mod common;
use assist::conv::{Image, Stop};
use assist::engine::{Answer, Session};
use assist::form::Form;
use assist::json::{self, Json};
use assist::tools::settings::SettingsTools;
use common::Rec;
use common::stage::{Stage, describe};
use std::path::Path;

const BUDGET: usize = 64 << 20;
const SCHEMA: &str = r#"{"type":"object","properties":{"titel":{"type":"string"}},"required":["titel"]}"#;
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const JPEG: &str = "/9j/4AAQSkZJRgABAQ==";

/// A helper that keeps its request line and answers with the form's JSON.
fn stage(name: &str, description: &str) -> (Stage, std::path::PathBuf) {
    let s = Stage::new(name);
    let path = s.helper(r#"cat > request
echo '{"text":"{\"titel\":\"Faust\"}"}'
echo '{"done":true,"stop":"end","error":null}'"#);
    let home = s.home();
    describe(&home, "abo", &format!("bitsos_helper = 4\nname = Abo\npath = {}\n{description}", path.display()), 0o644);
    (s, home)
}

fn pictures(n: usize) -> Vec<Image> {
    [("image/png", PNG), ("image/jpeg", JPEG)].iter().cycle().take(n).map(|(t, d)| Image { media_type: (*t).into(), base64: (*d).into() }).collect()
}

/// A program's question as `assist --once --json-schema` asks it (`unnamed`: as a program's line asks it).
fn program_question(s: &Stage, home: &Path, images: Vec<Image>, unnamed: bool) -> (Result<Stop, String>, Rec) {
    let tools = SettingsTools { settings: &s.w };
    let mut session = Session::new(&s.w, &tools, BUDGET);
    session.helpers = Some(home.to_path_buf());
    session.program = true;
    session.unnamed = unnamed;
    session.conv.schema = Some(Form::parse(SCHEMA).unwrap().schema().clone());
    let mut ui = Rec::new(Answer::CannotAsk);
    let r = session.ask_with("Welches Buch ist das?", images, &mut ui);
    (r, ui)
}

/// A helper that reads version 6 gets the form as `schema`, every picture as `images`, `keep: false` and neither
/// tools nor a bell; without them claude-abo could not hold its model to the form, would see one page of several
/// and would keep the program's question in a session.
#[test]
fn a_helper_that_reads_version_6_gets_the_form_every_picture_and_keep_false() {
    let (s, home) = stage("form-v6", "pictures = yes\nrequest = 6\n");
    let (r, ui) = program_question(&s, &home, pictures(3), false);
    assert_eq!((r, ui.text.as_str()), (Ok(Stop::End), r#"{"titel":"Faust"}"#), "{:?}", ui.logs);
    let req = json::parse(s.file("request").trim()).unwrap();
    assert_eq!(req.get("schema"), Some(Form::parse(SCHEMA).unwrap().schema()));
    assert_eq!((req.get("keep"), req.get("own_tools")), (Some(&Json::Bool(false)), Some(&Json::Bool(false))));
    for absent in ["tools", "tool_socket", "bell", "tools_system"] {
        assert!(req.get(absent).is_none(), "a program's question has no {absent}: {}", req.to_text());
    }
    assert!(req.str("system").is_some_and(|t| t.contains("There is no chat") && t.contains("JSON Schema")), "the program's own prompt");
    let Some(Json::Arr(messages)) = req.get("messages") else { panic!("no messages") };
    let last = messages.last().unwrap();
    assert_eq!(last.str("text"), Some("Welches Buch ist das?"), "the form goes as a field, not in words");
    let Some(Json::Arr(images)) = last.get("images") else { panic!("no images: {}", last.to_text()) };
    assert_eq!(images.iter().filter_map(|i| i.str("media_type")).collect::<Vec<_>>(), ["image/png", "image/jpeg", "image/png"]);
    assert!(last.get("image").is_none());
}

/// A helper of version 5 that takes pictures gets one as `image`, the form in words and no field of version 6
/// (`schema`, `keep`) its description does not announce; two pictures end the question
/// before it is started, and so does one for a helper that takes none. Without that a program would get an answer
/// about a book whose second page or whose picture never arrived.
#[test]
fn a_helper_of_version_5_gets_one_picture_and_the_form_in_words_or_nothing() {
    let (s, home) = stage("form-v5", "pictures = yes\n");
    let (r, ui) = program_question(&s, &home, pictures(1), false);
    assert_eq!(r, Ok(Stop::End), "{:?}", ui.logs);
    let req = json::parse(s.file("request").trim()).unwrap();
    assert!(req.get("schema").is_none() && req.get("keep").is_none(), "no field of version 6: {}", req.to_text());
    let Some(Json::Arr(messages)) = req.get("messages") else { panic!("no messages") };
    let last = messages.last().unwrap();
    assert_eq!(last.get("image").and_then(|i| i.str("media_type")), Some("image/png"));
    assert!(last.str("text").is_some_and(|t| t.starts_with("Welches Buch ist das?\n\nAnswer with exactly one JSON value") && t.contains(r#""required":["titel"]"#)));
    std::fs::remove_file(s.dir.join("request")).unwrap();
    let (r, _) = program_question(&s, &home, pictures(2), false);
    assert!(r.as_ref().is_err_and(|e| e.contains("„h“ nimmt nur ein Bild je Frage") && e.contains("die Frage hat 2")), "{r:?}");
    assert!(!s.dir.join("request").exists(), "the helper was not started");

    let (s, home) = stage("form-v5-text", "request = 6\n");
    let (r, _) = program_question(&s, &home, pictures(1), false);
    assert!(r.as_ref().is_err_and(|e| e.contains("„h“ nimmt keine Bilder")), "{r:?}");
    assert!(!s.dir.join("request").exists(), "the helper was not started");
}

/// A helper's own words when it fails stand in no sentence of a question asked over a program's line (they may name
/// the service behind it); the log keeps them, and `assist --once` still says them. Without the rule the program on
/// its line read whatever the helper said, with its name in it.
#[test]
fn a_helpers_own_error_words_stay_in_the_log_for_a_program_on_its_line() {
    let s = Stage::new("form-said");
    s.helper(r#"cat > /dev/null
echo '{"done":true,"stop":"error","error":"Geheimdienst ist nicht angemeldet."}'"#);
    let home = s.home();
    let (r, _) = program_question(&s, &home, Vec::new(), false);
    assert_eq!(r, Err("Geheimdienst ist nicht angemeldet.".into()), "assist --once says them");
    let (r, ui) = program_question(&s, &home, Vec::new(), true);
    assert_eq!(r, Err("Das Hilfsprogramm von „h“ hat einen Fehler gemeldet; er steht im Protokoll.".into()));
    assert!(ui.logs.iter().any(|l| l.contains("Geheimdienst ist nicht angemeldet")), "{:?}", ui.logs);
}

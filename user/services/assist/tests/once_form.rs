//! A program's question through the real `assist --once` against a real settingsd and a fake provider of each HTTP
//! kind: the form goes into the provider's own structured-output field, the pictures into the request, stdout gets
//! exactly one JSON value that fits or the exit code says why not, and the key appears nowhere.

mod common;
use assist::json::{self, Json};
use common::stage::Stage;
use common::{Fake, Hit, KEY, Reply, World, text_stream};
use std::path::{Path, PathBuf};
use std::process::Command;

const SCHEMA: &str = r#"{"type":"object","properties":{"titel":{"type":"string"},"seiten":{"type":"integer"}},"required":["titel","seiten"]}"#;
const FITS: &str = r#"{"titel": "Faust", "seiten": 464}"#;
const WRONG: &str = r#"{"titel": "Faust", "seiten": "vierhundert"}"#;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nein Bild";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0ein Foto";

/// A world whose chat provider `p` of `kind` is the fake, its files in a folder of their own.
fn world(name: &str, kind: &str, fake: &Fake, place: &str) -> (World, PathBuf) {
    let w = World::new(name);
    w.listen();
    w.provider("p", kind, &fake.address(kind), place, Some(KEY));
    w.set("ai.role.chat", "p");
    let files = w.root.join("files");
    std::fs::create_dir_all(&files).unwrap();
    for (f, data) in [("schema.json", SCHEMA.as_bytes()), ("a.png", PNG), ("b.jpg", JPEG)] {
        std::fs::write(files.join(f), data).unwrap();
    }
    (w, files)
}

/// The program's exit code, stdout and stderr; the key is in neither.
/// Helper descriptions are read from the world's own home, never from the host user's.
fn once(w: &World, files: &Path, args: &[&str]) -> (i32, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_assist"));
    c.env("HOME", w.root.join("home")).arg("--socket").arg(&w.socket).arg("--once").args(args).current_dir(files);
    let o = c.output().unwrap();
    let (stdout, stderr) = (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned());
    assert!(!stdout.contains(KEY) && !stderr.contains(KEY), "the key was printed: {stderr}");
    (o.status.code().unwrap_or(-1), stdout, stderr)
}

fn b64(data: &[u8]) -> String {
    let mut s = String::new();
    mcpreg::base64_into(data, &mut s);
    s
}

/// The form and the pictures where each kind takes them, and that the request offers no tools.
fn form_and_pictures(kind: &str, hit: &Hit) {
    let body = hit.json();
    assert!(body.get("tools").is_none(), "a program's question offers no tools: {}", hit.body);
    let schema = match kind {
        "anthropic" => {
            let format = body.get("output_config").and_then(|o| o.get("format")).unwrap();
            assert_eq!(format.str("type"), Some("json_schema"));
            format.get("schema")
        }
        "openai" => {
            let format = body.get("response_format").unwrap();
            assert_eq!(format.str("type"), Some("json_schema"));
            let s = format.get("json_schema").unwrap();
            assert_eq!(s.get("strict"), Some(&Json::Bool(true)), "every property is required: the strict mode holds");
            s.get("schema")
        }
        _ => {
            let text = body.get("generationConfig").and_then(|g| g.get("responseFormat")).and_then(|r| r.get("text")).unwrap();
            assert_eq!(text.str("mimeType"), Some("APPLICATION_JSON"));
            text.get("schema")
        }
    };
    assert_eq!(schema.and_then(|s| s.get("additionalProperties")), Some(&Json::Bool(false)), "the object goes closed: {}", hit.body);
    for (media, data) in [("image/png", b64(PNG)), ("image/jpeg", b64(JPEG))] {
        let wanted = match kind {
            "openai" => format!("data:{media};base64,{data}"),
            _ => data,
        };
        assert!(hit.body.contains(&wanted) && hit.body.contains(media), "{kind}: the picture {media} is not in the request");
    }
}

/// Each HTTP kind gets the form in its own field and both pictures, and stdout holds exactly the answer's JSON value;
/// without the field the provider would not be held to the form, without the pictures the answer would be made up.
#[test]
fn a_fitting_answer_comes_out_as_one_json_value_from_every_kind() {
    for kind in ["anthropic", "openai", "gemini"] {
        let fake = Fake::start(move |_, _| Reply::Sse(text_stream(kind, FITS)));
        let (w, files) = world(&format!("once-fits-{kind}"), kind, &fake, "local");
        let (code, stdout, stderr) = once(&w, &files, &["--json-schema", "schema.json", "--image", "a.png", "--image", "b.jpg", "--role", "chat", "Welches Buch ist das?"]);
        assert_eq!((code, stdout.as_str()), (0, "{\"titel\":\"Faust\",\"seiten\":464}\n"), "{kind}: {stderr}");
        let hits = fake.hits();
        assert_eq!(hits.len(), 1, "{kind}: one question, one request");
        form_and_pictures(kind, &hits[0]);
    }
}

/// An answer that does not fit is asked once more, naming the fault, and the second one that fits comes out; without
/// the repair turn one stray quote of the model would cost the program its answer.
#[test]
fn an_answer_that_does_not_fit_is_repaired_on_the_second_turn() {
    let fake = Fake::start(|_, n| Reply::Sse(text_stream("anthropic", if n == 1 { WRONG } else { FITS })));
    let (w, files) = world("once-repaired", "anthropic", &fake, "local");
    let (code, stdout, stderr) = once(&w, &files, &["--json-schema", "schema.json", "Welches Buch ist das?"]);
    assert_eq!((code, stdout.as_str()), (0, "{\"titel\":\"Faust\",\"seiten\":464}\n"), "{stderr}");
    assert!(stderr.contains("seiten: want integer, got string; asked once more"), "{stderr}");
    let hits = fake.hits();
    assert_eq!(hits.len(), 2);
    let second = hits[1].json();
    let messages = second.get("messages").map(Json::to_text).unwrap();
    assert!(messages.contains("does not fit the JSON Schema: seiten: want integer, got string"), "the fault is named: {messages}");
    assert!(messages.contains("vierhundert"), "the wrong answer stays in the conversation it is repaired in: {messages}");
    assert!(second.get("output_config").is_some(), "the form goes again");
}

/// A second answer that does not fit ends with code 4 and nothing on stdout; without the code a program would take a
/// half-fitting answer for its data.
#[test]
fn a_second_answer_that_does_not_fit_ends_with_code_4() {
    let fake = Fake::start(|_, _| Reply::Sse(text_stream("openai", WRONG)));
    let (w, files) = world("once-refused", "openai", &fake, "local");
    let (code, stdout, stderr) = once(&w, &files, &["--json-schema", "schema.json", "Welches Buch ist das?"]);
    assert_eq!((code, stdout.as_str()), (4, ""), "{stderr}");
    assert!(stderr.contains("Die Antwort passt auch beim zweiten Mal nicht zum Schema (seiten: want integer, got string)."), "{stderr}");
    assert_eq!(fake.hits().len(), 2, "exactly one repair turn");
}

/// A wrong call ends with code 2 and a German sentence before anything is asked: a picture one byte over the Claude
/// API's 10 MB of base64, a ninth picture, a keyword the part does not hold, a file that is no picture. Without the
/// checks the provider would get them and answer a too big picture with a 400 instead of saying why.
#[test]
fn a_wrong_call_ends_with_code_2_before_anything_is_asked() {
    let fake = Fake::start(|_, _| Reply::Sse(text_stream("anthropic", FITS)));
    let (w, files) = world("once-wrong", "anthropic", &fake, "local");
    let mut big = PNG.to_vec();
    // One byte over the Claude API's 10 MB of base64 per picture (7.5 MB raw).
    big.resize(7_500_001, 0);
    std::fs::write(files.join("big.png"), &big).unwrap();
    std::fs::write(files.join("min.json"), r#"{"type":"object","properties":{"seiten":{"type":"integer","minimum":0}}}"#).unwrap();
    std::fs::write(files.join("text.png"), "kein Bild").unwrap();
    let nine: Vec<&str> = (0..9).flat_map(|_| ["--image", "a.png"]).chain(["?"]).collect();
    for (args, said) in [
        (vec!["--image", "big.png", "?"], "„big.png“ ist mit 7,5 MB zu groß: ein Bild darf höchstens 7,5 MB haben (10 MB in Base64, mehr nimmt die Claude-API nicht)."),
        (nine, "Höchstens 8 Bilder je Frage; „a.png“ wäre das 9."),
        (vec!["--json-schema", "min.json", "?"], "Das Schema benutzt „minimum“ (bei „seiten“). assist --once kennt davon nur:"),
        (vec!["--image", "text.png", "?"], "„text.png“ ist kein PNG- oder JPEG-Bild."),
    ] {
        let (code, stdout, stderr) = once(&w, &files, &args);
        assert_eq!((code, stdout.as_str()), (2, ""), "{args:?}: {stderr}");
        assert!(stderr.contains(said), "{args:?}: {stderr}");
    }
    assert_eq!(fake.connections(), 0, "nothing was asked");
}

/// A role nobody set ends with code 1 and says which key is missing; without it the chat's provider would answer a
/// question meant for another. A set fallback list is no role either: without that `--role chat_fallback` would take
/// the list `p` for the provider and ask it.
#[test]
fn a_role_that_is_not_set_ends_with_code_1() {
    let fake = Fake::start(|_, _| Reply::Sse(text_stream("anthropic", FITS)));
    let (w, files) = world("once-role", "anthropic", &fake, "local");
    let (code, stdout, stderr) = once(&w, &files, &["--role", "notizen", "--json-schema", "schema.json", "?"]);
    assert_eq!((code, stdout.as_str()), (1, ""), "{stderr}");
    assert!(stderr.contains("Die Rolle „notizen“ gibt es in den Einstellungen nicht (ai.role.notizen)."), "{stderr}");
    w.set("ai.role.chat_fallback", "p");
    let (code, stdout, stderr) = once(&w, &files, &["--role", "chat_fallback", "?"]);
    assert_eq!((code, stdout.as_str()), (1, ""), "a fallback list is no role: {stderr}");
    assert!(stderr.contains("Die Rolle „chat_fallback“ gibt es in den Einstellungen nicht (ai.role.chat_fallback)."), "{stderr}");
    assert_eq!(fake.connections(), 0);
}

/// "Nur lokal" keeps a program's question and its pictures from a cloud provider; without it a program could send
/// Georg's pictures out against his setting.
#[test]
fn nur_lokal_holds_for_a_program_s_question() {
    let fake = Fake::start(|_, _| Reply::Sse(text_stream("gemini", FITS)));
    let (w, files) = world("once-local", "gemini", &fake, "cloud");
    w.set("ai.local_only", true);
    let (code, stdout, stderr) = once(&w, &files, &["--json-schema", "schema.json", "--image", "a.png", "?"]);
    assert_eq!((code, stdout.as_str()), (1, ""), "{stderr}");
    assert!(stderr.contains("„Nur lokal“ ist eingeschaltet"), "{stderr}");
    assert_eq!(fake.connections(), 0, "the cloud provider was not contacted");
}

/// A cloud provider (here a helper of version 5) gets the question with the cloud notice on stderr and the form in
/// words, and its fitting answer comes out; without the notice a program's question would leave the machine unsaid,
/// without the words a helper of version 5 would not know the form.
#[test]
fn a_cloud_helper_of_version_5_is_announced_and_gets_the_form_in_words() {
    let s = Stage::new("once-cloud");
    s.w.listen();
    let path = s.script("helper", &format!("cat > request\necho '{{\"text\":{}}}'\necho '{{\"done\":true,\"stop\":\"end\",\"error\":null}}'", Json::from(FITS).to_text()));
    s.provider("abo", &path, "cloud");
    s.w.set("ai.role.chat", "abo");
    std::fs::write(s.dir.join("schema.json"), SCHEMA).unwrap();
    let (code, stdout, stderr) = once(&s.w, &s.dir, &["--json-schema", "schema.json", "Welches Buch ist das?"]);
    assert_eq!((code, stdout.as_str()), (0, "{\"titel\":\"Faust\",\"seiten\":464}\n"), "{stderr}");
    assert!(stderr.contains("assist: geht an abo"), "the cloud notice: {stderr}");
    let req = json::parse(s.file("request").trim()).unwrap();
    assert!(req.get("schema").is_none() && req.get("images").is_none(), "no field of version 6 for a helper that does not read it");
    assert!(req.get("keep").is_none(), "keep is a field of version 6 too");
    let text = req.get("messages").map(Json::to_text).unwrap();
    assert!(text.contains("Answer with exactly one JSON value that fits this JSON Schema") && text.contains("additionalProperties"), "{text}");
}

/// A model that declines the form (OpenAI's `delta.refusal`) ends with code 3, nothing on stdout and the refusal said
/// as one; without the refusal flag it would count as an empty answer ("leere Antwort"), and the program's log
/// would blame the provider for nothing instead of naming the refusal.
#[test]
fn a_refused_form_ends_with_code_3() {
    let refusal = "data: {\"choices\":[{\"index\":0,\"delta\":{\"refusal\":\"Dabei helfe ich nicht.\"},\"finish_reason\":null}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let fake = Fake::start(move |_, _| Reply::Sse(refusal.as_bytes().to_vec()));
    let (w, files) = world("once-refusal", "openai", &fake, "local");
    let (code, stdout, stderr) = once(&w, &files, &["--json-schema", "schema.json", "?"]);
    assert_eq!((code, stdout.as_str()), (3, ""), "{stderr}");
    assert!(stderr.contains("Der Anbieter hat die Antwort abgelehnt.") && !stderr.contains("leere Antwort"), "{stderr}");
    assert!(!stderr.contains("Dabei helfe ich nicht."), "the refusal's words are not the answer: {stderr}");
    assert_eq!(fake.hits().len(), 1, "a refusal is not repaired");
}

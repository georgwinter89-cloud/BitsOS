//! A program's question through `assist serve` (Georg 08.12.2026, "Weg 1"), over the real socket with a real
//! settingsd and the fake provider, as bitscomp hands it on from a program window's line: the value that fits (after
//! one repair), every refusal before the provider is asked, the memory bound, a program that goes away, a peer that
//! is not the desktop, and no line back that names the provider or carries its key.

mod common;
use assist::json::{self, Json};
use assist::once::args::{FILE_MAX, TEXT_MAX};
use assist::serve::events::Events;
use assist::serve::peer::Gate;
use assist::serve::program::{ENTRY, RUNNING};
use assist::serve::{self, Parts};
use assist::tools::both::Tools;
use assist::tools::local::Why;
use common::{Fake, Hit, KEY, Reply, World, text_stream};
use settingsd::peer::{Peer, Source};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SCHEMA: &str = r#"{"type":"object","properties":{"titel":{"type":"string"},"seiten":{"type":"integer"}},"required":["titel","seiten"]}"#;
const FITS: &str = r#"{"titel": "Faust", "seiten": 464}"#;
const WRONG: &str = r#"{"titel": "Faust"}"#;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nein Bild";
/// The provider's id, model and address must not reach the program; the test names them so they can be looked for.
const PROVIDER: &str = "geheimanbieter";

struct Svc {
    w: Arc<World>,
    path: PathBuf,
    events: Arc<Mutex<Vec<String>>>,
    chats: PathBuf,
}

/// The service, served to the session's compositor (`desktop` true) or to another program of the same user.
fn svc(name: &str, budget: usize, desktop: bool) -> Svc {
    let w = Arc::new(World::new(name));
    let path = w.sockets.join("assist.sock");
    let (l, _) = serve::bind::bind_by(&path, &|_| unreachable!(), &|_| unreachable!()).unwrap();
    let (ev, events) = Events::capture("assist");
    let exe = if desktop { "/boot/BITSOS2/bin/bitscomp" } else { "/data/pakete/notizen/bin/notizen" };
    let gate = Gate { uid: 1000, seen: Box::new(move |_| Peer { pid: 412, uid: Some(1000), exe: Some(exe.into()), by: Source::Kernel, mcp_run: Some(false) }), holder: Box::new(|| Ok(Some("holder=412\n".into()))) };
    let chats = w.root.join("chats");
    let parts = Parts {
        settings: w.clone(),
        tools: Box::new(|s, seat| Box::new(Tools::new(s, Err(Why::Absent)).with_native(seat.chat).with_desk(seat.desk))),
        budget: Box::new(move || budget),
        gate,
        events: ev,
        question_wait: Duration::from_secs(5),
        desk_wait: Duration::from_secs(5),
        stranger_idle: serve::conn::STRANGER_IDLE,
        chats: chats.clone(),
    };
    let ctx = serve::start(parts).unwrap();
    std::thread::spawn(move || serve::serve(&ctx, &l));
    Svc { w, path, events, chats }
}

impl Svc {
    fn fake(&self, handler: impl Fn(&Hit, usize) -> Reply + Send + Sync + 'static) -> Fake {
        let fake = Fake::start(handler);
        self.w.provider(PROVIDER, "anthropic", &fake.address("anthropic"), "local", Some(KEY));
        self.w.set("ai.role.chat", PROVIDER);
        fake
    }

    fn connect(&self) -> Line {
        let s = UnixStream::connect(&self.path).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        Line { r: BufReader::new(s.try_clone().unwrap()), w: s }
    }

    fn events(&self) -> String {
        self.events.lock().unwrap().join("\n")
    }

    /// Waits for the event `name` (a question's end comes on its own thread).
    fn event(&self, name: &str) -> String {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(l) = self.events.lock().unwrap().iter().find(|l| l.contains(name)) {
                return l.clone();
            }
            assert!(Instant::now() < end, "no {name}: {}", self.events());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// bitscomp's end of the service's socket.
struct Line {
    r: BufReader<UnixStream>,
    w: UnixStream,
}

impl Line {
    fn send(&mut self, j: &Json) {
        writeln!(self.w, "{}", j.to_text()).unwrap();
    }
    fn picture(&mut self, id: i64, data: &[u8]) {
        let mut b64 = String::new();
        mcpreg::base64_into(data, &mut b64);
        self.send(&Json::obj().with("op", "program_picture").with("id", id).with("data", b64));
    }
    fn cancel(&mut self, id: i64) {
        self.send(&Json::obj().with("op", "program_cancel").with("id", id));
    }
    fn ask(&mut self, id: i64, text: &str) {
        self.send(&Json::obj().with("op", "program").with("id", id).with("program", "Notizen").with("schema", json::parse(SCHEMA).unwrap()).with("text", text));
    }
    fn line(&mut self) -> (Json, String) {
        let mut l = String::new();
        assert!(self.r.read_line(&mut l).unwrap() > 0, "the service closed the line");
        (json::parse(l.trim()).unwrap(), l)
    }
    /// The one line of question `id`: its code and its value or sentence.
    fn answer(&mut self, id: i64) -> (i64, Json) {
        let (got, code, rest) = self.next_answer();
        assert_eq!(got, id);
        (code, rest)
    }
    /// The id of the question whose line comes next.
    fn answer_any(&mut self) -> i64 {
        self.next_answer().0
    }
    fn next_answer(&mut self) -> (i64, i64, Json) {
        let (j, raw) = self.line();
        assert_eq!(j.str("op"), Some("program"), "{raw}");
        assert!(!raw.contains(KEY) && !raw.contains(PROVIDER) && !raw.contains("model-rec") && !raw.contains("127.0.0.1"), "the line names the provider: {raw}");
        let code = j.get("code").and_then(Json::as_i64).unwrap();
        let rest = if code == 0 { j.get("value").cloned().unwrap() } else { Json::from(j.str("message").unwrap()) };
        (j.get("id").and_then(Json::as_i64).unwrap(), code, rest)
    }
}

fn chats_written(s: &Svc) -> usize {
    std::fs::read_dir(&s.chats).map_or(0, |d| d.count())
}

/// A judged program's question runs `assist --once`'s engine: its picture and schema go to the provider (no tools),
/// an answer that does not fit is asked once more, and the value that fits comes back on the question's line. The
/// journal names the program; no chat is written. Without the request the service answers `unknown_op`.
#[test]
fn a_judged_programs_question_gets_the_value_that_fits() {
    let s = svc("prog-fits", 64 << 20, true);
    let fake = s.fake(|_, n| Reply::Sse(text_stream("anthropic", if n == 1 { WRONG } else { FITS })));
    let mut l = s.connect();
    l.picture(7, PNG);
    l.ask(7, "Wie heißt das Buch?");
    let (code, value) = l.answer(7);
    assert_eq!((code, value.to_text()), (0, json::parse(FITS).unwrap().to_text()));
    let hits = fake.hits();
    assert_eq!(hits.len(), 2, "the first answer did not fit: asked once more");
    let first = hits[0].json();
    assert!(first.get("tools").is_none(), "a program's question offers no tools: {}", hits[0].body);
    assert!(first.get("output_config").and_then(|o| o.get("format")).is_some(), "the schema goes to the provider");
    let mut b64 = String::new();
    mcpreg::base64_into(PNG, &mut b64);
    assert!(hits[0].body.contains(&b64), "the picture goes with the question");
    let ev = s.event("serve.program.end");
    assert!(ev.contains("program=Notizen") && ev.contains("code=0"), "{ev}");
    assert!(s.events().contains("serve.program client=") && s.events().contains("pictures=1"), "{}", s.events());
    assert_eq!(chats_written(&s), 0, "a program's question writes no chat");
}

/// A ninth picture, a picture too big or no picture at all, words over an argument's length and a schema the form
/// does not take are wrong questions (code 2), answered before the provider is asked. Without the checks each would
/// go to the provider (or a ninth picture past the bound assist --once holds).
#[test]
fn a_wrong_question_is_refused_before_the_provider_is_asked() {
    let s = svc("prog-wrong", 256 << 20, true);
    let fake = s.fake(|_, _| Reply::Sse(text_stream("anthropic", FITS)));
    let mut l = s.connect();
    for _ in 0..9 {
        l.picture(1, PNG);
    }
    l.ask(1, "Neun Bilder?");
    let (code, why) = l.answer(1);
    assert!(code == 2 && why.as_str().unwrap().contains("Höchstens 8 Bilder"), "{code} {}", why.to_text());
    let mut big = PNG.to_vec();
    big.resize(FILE_MAX + 1, 0);
    l.picture(2, &big);
    l.ask(2, "Zu groß?");
    let (code, why) = l.answer(2);
    assert!(code == 2 && why.as_str().unwrap().contains("höchstens 7,5 MB"), "{code} {}", why.to_text());
    l.picture(3, b"GIF89a");
    l.ask(3, "Ein GIF?");
    let (code, why) = l.answer(3);
    assert!(code == 2 && why.as_str().unwrap().contains("kein PNG- oder JPEG-Bild"), "{code} {}", why.to_text());
    l.ask(4, &"x".repeat(TEXT_MAX + 1));
    let (code, why) = l.answer(4);
    assert!(code == 2 && why.as_str().unwrap().contains("zu lang"), "{code} {}", why.to_text());
    l.send(&Json::obj().with("op", "program").with("id", 5i64).with("program", "Notizen").with("schema", json::parse(r#"{"type":"object","oneOf":[]}"#).unwrap()).with("text", "?"));
    let (code, _) = l.answer(5);
    assert_eq!(code, 2, "a schema the form does not take");
    assert_eq!(fake.hits().len(), 0, "the provider was never asked");
    assert!(s.events().contains("serve.program.refused"), "{}", s.events());
}

/// What all questions hold together is bounded by the service's budget: a picture past it, and one whose line alone
/// is longer than the budget, are answered with code 1 when their question comes (asking later may find the memory)
/// and the provider is not asked. Without the bound a program could make the service hold pictures until the machine
/// has no memory left; without the head of a dropped line its question would go without the picture.
#[test]
fn questions_hold_at_most_the_services_budget() {
    let s = svc("prog-budget", 2000, true);
    let fake = s.fake(|_, _| Reply::Sse(text_stream("anthropic", FITS)));
    let mut l = s.connect();
    let mut pic = PNG.to_vec();
    pic.resize(900, 0);
    l.picture(1, &pic);
    l.picture(1, &pic);
    l.ask(1, "Passt das?");
    assert_eq!(l.answer(1), (1, Json::from(serve::program::FULL)));
    pic.resize(1800, 0);
    l.picture(2, &pic);
    l.ask(2, "Und das?");
    assert_eq!(l.answer(2), (1, Json::from(serve::program::FULL)));
    assert_eq!(fake.hits().len(), 0);
}

/// Pictures of a question that is never asked count too: with question A's picture held, question B's picture is
/// past the budget and refused (code 1 when B comes), even after A went and B alone would fit. Without the picture's
/// own check a program could hold pictures under ids it never asks, as many as it liked.
#[test]
fn pictures_of_a_question_never_asked_count_against_the_budget() {
    let budget = RUNNING + ENTRY + 1000;
    let s = svc("prog-pictures", budget, true);
    let fake = s.fake(|_, _| Reply::Sse(text_stream("anthropic", FITS)));
    let mut l = s.connect();
    let mut a = PNG.to_vec();
    a.resize((RUNNING + 600) / 4 * 3, 0);
    l.picture(1, &a);
    let mut b = PNG.to_vec();
    b.resize(600, 0);
    l.picture(2, &b);
    l.cancel(1);
    l.ask(2, "Und das?");
    assert_eq!(l.answer(2), (1, Json::from(serve::program::FULL)));
    assert_eq!(fake.hits().len(), 0);
}

/// A question at work holds its thread's stack and its session, not only its words: with a budget for two running
/// questions, a third one-letter question is answered with code 1 and the provider is asked twice only. Without the
/// count a program could start as many paid questions at once as the machine has threads.
#[test]
fn running_questions_count_their_thread_and_session() {
    let s = svc("prog-running", 2 * (RUNNING + ENTRY + 64), true);
    s.w.set("ai.timeout_s", 120i64);
    let fake = s.fake(|_, _| Reply::Hang(Vec::new()));
    let mut l = s.connect();
    l.ask(1, "a");
    l.ask(2, "b");
    let end = Instant::now() + Duration::from_secs(10);
    while fake.hits().len() < 2 {
        assert!(Instant::now() < end, "the provider was not asked twice");
        std::thread::sleep(Duration::from_millis(20));
    }
    l.ask(3, "c");
    assert_eq!(l.answer(3), (1, Json::from(serve::program::FULL)));
    assert_eq!(fake.hits().len(), 2, "the third question never reached the provider");
    l.cancel(1);
    l.cancel(2);
    let mut ended = [l.answer_any(), l.answer_any()];
    ended.sort_unstable();
    assert_eq!(ended, [1, 2]);
}

/// A program that goes away stops its question: bitscomp says `program_cancel` and the question's line comes with
/// code 1 while the provider still has not answered; a connection that ends stops its questions as well. Without the
/// stop the question would hang on until ai.timeout_s and pay for an answer nobody reads.
#[test]
fn a_program_that_goes_away_stops_its_question() {
    let s = svc("prog-gone", 64 << 20, true);
    s.w.set("ai.timeout_s", 120i64);
    let fake = s.fake(|_, _| Reply::Hang(Vec::new()));
    let mut l = s.connect();
    l.ask(1, "Antwortest du?");
    let end = Instant::now() + Duration::from_secs(10);
    while fake.hits().is_empty() {
        assert!(Instant::now() < end, "the provider was never asked");
        std::thread::sleep(Duration::from_millis(20));
    }
    let asked = Instant::now();
    l.send(&Json::obj().with("op", "program_cancel").with("id", 1i64));
    let (code, _) = l.answer(1);
    assert!(code == 1 && asked.elapsed() < Duration::from_secs(10), "{code} after {:?}", asked.elapsed());
    assert!(s.event("serve.program.end").contains("cancelled=true"));
    // bitscomp's connection ends while a question is at work: the question stops with it.
    let mut l = s.connect();
    l.ask(2, "Und jetzt?");
    while fake.hits().len() < 2 {
        assert!(Instant::now() < end + Duration::from_secs(10), "the provider was never asked again");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(l);
    let stop = Instant::now() + Duration::from_secs(10);
    while !s.events().lines().any(|e| e.contains("serve.program.end") && e.contains("id=2") && e.contains("cancelled=true")) {
        assert!(Instant::now() < stop, "the question went on without its asker: {}", s.events());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The program reads why the AI did not answer, never who the AI is: the provider's name, model and address are
/// out of the sentence (the journal keeps them), and the key is nowhere. Without the scrub the program would read
/// "Der Anbieter „geheimanbieter“ lehnt den Schlüssel ab".
#[test]
fn no_line_to_the_program_names_the_provider_or_carries_its_key() {
    let s = svc("prog-unnamed", 64 << 20, true);
    let _fake = s.fake(|_, _| Reply::Status(401, Vec::new(), format!(r#"{{"error":{{"message":"invalid x-api-key {KEY}"}}}}"#)));
    let mut l = s.connect();
    l.ask(1, "Wer bist du?");
    let (code, why) = l.answer(1);
    assert!(code == 1 && why.as_str().unwrap().contains("„***“ lehnt den Schlüssel ab"), "{code} {}", why.to_text());
    let ev = s.event("serve.program.end");
    assert!(ev.contains(PROVIDER) && !ev.contains(KEY), "the journal keeps the whole sentence, never the key: {ev}");
}

/// The sentence of one question of a service set up by `setup` (what it returns lives as long as the question), as
/// the program reads it, and the journal once the question ended.
fn said<T>(name: &str, setup: impl FnOnce(&Svc) -> T) -> (i64, String, String) {
    let s = svc(name, 64 << 20, true);
    let _kept = setup(&s);
    let mut l = s.connect();
    l.ask(1, "Wer bist du?");
    let (code, why) = l.answer(1);
    s.event("serve.program.end");
    (code, why.as_str().unwrap().to_string(), s.events())
}

/// Wherever a sentence names the provider, the program reads *** there: its model and its setting's name (a model
/// the provider does not know), its id in the list of those set up (no provider chosen), its helper's path, an IP
/// address its name led to, and the provider's own stop reason is in no sentence. The journal keeps each. Without the
/// whole-word and address rules each of these reached the program.
#[test]
fn no_sentence_names_the_provider_wherever_it_stands() {
    let (code, why, ev) = said("prog-model", |s| s.fake(|_, _| Reply::Status(404, Vec::new(), r#"{"error":{"type":"not_found_error"}}"#.into())));
    assert!(code == 1 && why.contains("Modell „***“") && why.contains("ai.provider.***.model"), "{code} {why}");
    assert!(ev.contains("model-rec") && ev.contains(&format!("ai.provider.{PROVIDER}.model")), "{ev}");
    let (code, why, ev) = said("prog-chosen", |s| {
        s.w.provider(PROVIDER, "anthropic", "https://ki.example", "cloud", Some(KEY));
        s.w.set("ai.role.chat", "");
    });
    assert!(code == 1 && why.contains("Eingerichtet sind: ***."), "{code} {why}");
    assert!(ev.contains(&format!("Eingerichtet sind: {PROVIDER}")), "{ev}");
    let (code, why, ev) = said("prog-helper", |s| {
        s.w.provider(PROVIDER, "program", "/data/geheim/helfer", "local", None);
        s.w.set("ai.role.chat", PROVIDER);
    });
    assert!(code == 1 && why.contains("(***)") && !why.contains("geheim"), "{code} {why}");
    assert!(ev.contains("/data/geheim/helfer"), "{ev}");
    let (code, why, ev) = said("prog-ip", |s| {
        s.w.provider(PROVIDER, "anthropic", "https://8.8.8.8:9", "local", Some(KEY));
        s.w.set("ai.role.chat", PROVIDER);
        s.w.set("ai.local_only", true);
    });
    assert!(code == 1 && why.contains("(***)") && !why.contains("8.8.8.8"), "{code} {why}");
    assert!(ev.contains("8.8.8.8"), "{ev}");
    let stop = String::from_utf8(text_stream("anthropic", FITS)).unwrap().replace("end_turn", "geheimer_grund");
    let (code, why, ev) = said("prog-stop", move |s| s.fake(move |_, _| Reply::Sse(stop.clone().into_bytes())));
    assert!(code == 3 && why.contains("vorzeitig beendet") && !why.contains("geheimer_grund"), "{code} {why}");
    assert!(ev.contains("geheimer_grund"), "the journal keeps the provider's reason: {ev}");
}

/// Only the desktop's compositor is served: another program of the same user that finds the socket gets
/// `not_allowed` for a question, and the provider is not asked. Without the gate any program could ask past
/// bitscomp's judgement of program windows.
#[test]
fn a_program_on_the_assistants_socket_itself_gets_nothing() {
    let s = svc("prog-stranger", 64 << 20, false);
    let fake = s.fake(|_, _| Reply::Sse(text_stream("anthropic", FITS)));
    let mut l = s.connect();
    l.picture(1, PNG);
    let (j, _) = l.line();
    assert_eq!(j.str("error"), Some("not_allowed"));
    l.ask(1, "Darf ich?");
    let (j, _) = l.line();
    assert_eq!(j.str("error"), Some("not_allowed"));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(fake.hits().len(), 0);
}

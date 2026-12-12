//! set.json's schema and the refusal rules (AS-1 (1)): what is offered, what is refused and with which reason.

use super::curve::Curve;
use super::manifest::{MS_MOST, REACH_MOST, parse};
use super::{Event, load};

/// A set with every kind of event and a variant, as the tests change it.
fn good() -> serde_json::Value {
    serde_json::json!({
        "v": 1,
        "id": "probe",
        "name_de": "Probe",
        "name_en": "Probe",
        "accent": "theme",
        "events": {
            "window-open": {"shader": "open.frag", "ms": 450, "curve": "out-cubic", "reach": 40},
            "window-close": {"shader": "close.frag", "ms": 350, "curve": "ease-in"},
            "workspace-switch": {"shader": "switch.frag", "ms": 550, "curve": "sweep"},
            "focus": {"shader": "focus.frag", "ms": 250, "curve": "ease-out"},
            "notice": {"shader": "notice.frag", "ms": 280, "ms_out": 240, "curve": "rise"},
            "assistant": {"shader": "assistant.frag"},
            "ambient": {"shader": "ambient.frag"},
            "boot": {"shader": "boot.frag", "ms": 0, "curve": "linear"}
        },
        "variants": {"glitch": {"as": "workspace-switch", "shader": "glitch.frag", "ms": 800, "curve": "linear"}}
    })
}

fn with(f: impl FnOnce(&mut serde_json::Value)) -> Result<super::manifest::Manifest, String> {
    let mut v = good();
    f(&mut v);
    parse(&v.to_string(), "probe")
}

/// Spec 7.2 schema 1: red if reading a valid set.json loses an event, a length, curve, reach or variant.
#[test]
fn a_whole_set_is_read_with_every_event_its_timing_and_its_variant() {
    let m = with(|_| {}).expect("the good set");
    assert_eq!((m.id.as_str(), m.name_de.as_str(), m.name_en.as_str()), ("probe", "Probe", "Probe"));
    assert_eq!(m.events.len(), 8);
    let open = &m.events[&Event::WindowOpen];
    assert_eq!((open.shader.as_str(), open.ms, open.curve, open.reach), ("open.frag", 450, Curve::OutCubic, 40));
    let notice = &m.events[&Event::Notice];
    assert_eq!((notice.ms, notice.ms_out), (280, 240));
    assert_eq!(m.events[&Event::Ambient].ms, 0, "a continuous event has no length");
    assert_eq!(m.events[&Event::Boot].ms, 0, "a boot without a leave");
    assert_eq!(m.variants["glitch"].of, Event::WorkspaceSwitch);
}

/// A-3: red if a set without a boot event is accepted, or one that leaves other events out is refused.
#[test]
fn a_set_may_leave_events_out_but_never_its_start_screen() {
    let m = with(|v| {
        let e = v["events"].as_object_mut().unwrap();
        e.retain(|k, _| k == "ambient" || k == "boot");
    })
    .expect("its start screen and one event is a set");
    assert_eq!(m.events.keys().copied().collect::<Vec<_>>(), [Event::Ambient, Event::Boot]);
    let got = with(|v| v["events"].as_object_mut().unwrap().retain(|k, _| k != "boot"));
    assert!(got.as_ref().is_err_and(|e| e.contains("no \"boot\" event")), "A-3: every set brings its start screen: {got:?}");
}

/// Spec 7.2: red if an id outside [a-z0-9-]{1,32}, or one that is not its folder's name, is accepted.
#[test]
fn the_id_is_the_folder_and_a_plain_word() {
    for (id, folder) in [("Probe", "Probe"), ("pro be", "pro be"), ("probe_1", "probe_1"), ("", ""), ("ü", "ü")] {
        let mut v = good();
        v["id"] = id.into();
        let got = parse(&v.to_string(), folder);
        assert!(got.as_ref().is_err_and(|e| e.contains("[a-z0-9-]")), "id {id:?}: {got:?}");
    }
    let long = "a".repeat(33);
    let mut v = good();
    v["id"] = long.as_str().into();
    assert!(parse(&v.to_string(), &long).is_err(), "33 characters");
    let thirty_two = "a".repeat(32);
    v["id"] = thirty_two.as_str().into();
    assert!(parse(&v.to_string(), &thirty_two).is_ok(), "32 characters");
    let got = parse(&good().to_string(), "other");
    assert!(got.is_err_and(|e| e.contains("folder")), "an id that is not its folder's name");
}

/// Spec §3 (refuse, never ignore): red if an unknown key, event or value in set.json is silently skipped.
#[test]
fn what_the_schema_does_not_name_is_refused_not_ignored() {
    let cases: Vec<(&str, Box<dyn FnOnce(&mut serde_json::Value)>)> = vec![
        ("unknown key", Box::new(|v| v["colour"] = "red".into())),
        (
            "unknown event",
            Box::new(|v| {
                v["events"]["window-shake"] = serde_json::json!({"shader": "a.frag", "ms": 10, "curve": "linear"})
            }),
        ),
        ("unknown key", Box::new(|v| v["events"]["focus"]["speed"] = 2.into())),
        ("unknown key", Box::new(|v| v["variants"]["glitch"]["speed"] = 2.into())),
        ("must be 1", Box::new(|v| v["v"] = 2.into())),
        ("must be 1", Box::new(|v| v.as_object_mut().unwrap().retain(|k, _| k != "v"))),
        ("accent", Box::new(|v| v["accent"] = "#00ff00".into())),
        ("name_de", Box::new(|v| v["name_de"] = "".into())),
        ("name_en", Box::new(|v| v["name_en"] = "x".repeat(65).into())),
        ("name_de", Box::new(|v| v["name_de"] = "a\u{7}b".into())),
        ("no events", Box::new(|v| v["events"] = serde_json::json!({}))),
        ("events", Box::new(|v| v["events"] = serde_json::json!([]))),
        ("variants", Box::new(|v| v["variants"] = serde_json::json!([]))),
    ];
    for (want, f) in cases {
        let got = with(f);
        assert!(got.as_ref().is_err_and(|e| e.contains(want)), "want {want:?}, got {got:?}");
    }
    assert!(parse("{", "probe").is_err_and(|e| e.contains("no JSON")));
    assert!(parse("[1]", "probe").is_err_and(|e| e.contains("no object")));
}

/// Spec 7.2: red if a shader path may leave the set's folder (../, /, a subfolder) or names no .frag file.
#[test]
fn a_shader_is_a_plain_file_of_the_folder() {
    for name in ["../x.frag", "a/b.frag", "/etc/x.frag", "x.glsl", ".frag", "x y.frag", "x.frag/", "ä.frag", "..frag"]
    {
        let got = with(|v| v["events"]["ambient"]["shader"] = name.into());
        assert!(got.as_ref().is_err_and(|e| e.contains("plain file name")), "{name:?}: {got:?}");
    }
    assert!(
        with(|v| v["events"]["ambient"].as_object_mut().unwrap().clear())
            .is_err_and(|e| e.contains("\"shader\" is missing"))
    );
}

/// Spec 7.2 limits: red if a length, curve, reach, ms_out or still beyond its rule or its event is accepted.
#[test]
fn lengths_curves_and_reach_stay_in_their_limits() {
    let over = MS_MOST + 1;
    let cases: Vec<(&str, Box<dyn FnOnce(&mut serde_json::Value)>)> = vec![
        ("\"ms\"", Box::new(move |v| v["events"]["window-open"]["ms"] = over.into())),
        ("\"ms\" must be 1", Box::new(|v| v["events"]["window-open"]["ms"] = 0.into())),
        ("\"ms\"", Box::new(|v| v["events"]["window-open"]["ms"] = (-5).into())),
        ("\"ms\"", Box::new(|v| v["events"]["window-open"]["ms"] = 2.5.into())),
        ("\"ms\"", Box::new(|v| v["events"]["window-open"]["ms"] = "450".into())),
        (
            "needs \"ms\" and \"curve\"",
            Box::new(|v| v["events"]["focus"].as_object_mut().unwrap().retain(|k, _| k != "ms")),
        ),
        (
            "needs \"ms\" and \"curve\"",
            Box::new(|v| v["events"]["boot"].as_object_mut().unwrap().retain(|k, _| k != "curve")),
        ),
        ("curve \"bounce\"", Box::new(|v| v["events"]["focus"]["curve"] = "bounce".into())),
        ("no \"ms\" or \"curve\"", Box::new(|v| v["events"]["ambient"]["ms"] = 300.into())),
        ("no \"ms\" or \"curve\"", Box::new(|v| v["events"]["assistant"]["curve"] = "linear".into())),
        ("ms_out", Box::new(|v| v["events"]["notice"].as_object_mut().unwrap().retain(|k, _| k != "ms_out"))),
        ("only the notice", Box::new(|v| v["events"]["focus"]["ms_out"] = 100.into())),
        ("\"reach\"", Box::new(|v| v["events"]["ambient"]["reach"] = (REACH_MOST + 1).into())),
        ("only the boot", Box::new(|v| v["events"]["focus"]["still"] = true.into())),
        ("true or false", Box::new(|v| v["events"]["boot"]["still"] = "yes".into())),
    ];
    for (want, f) in cases {
        let got = with(f);
        assert!(got.as_ref().is_err_and(|e| e.contains(want)), "want {want:?}, got {got:?}");
    }
    assert!(with(|v| v["events"]["window-open"]["ms"] = MS_MOST.into()).is_ok(), "the limit itself");
    assert!(with(|v| v["events"]["ambient"]["reach"] = REACH_MOST.into()).is_ok());
    let still = with(|v| v["events"]["boot"]["still"] = true.into()).expect("a still start screen");
    assert!(still.events[&Event::Boot].still && !still.events[&Event::Focus].still);
}

/// Spec 7.2 variants: red if a variant takes an event's name or plays as a continuous event or the boot.
#[test]
fn a_variant_plays_as_a_one_shot_event_under_its_own_name() {
    let cases: Vec<(&str, Box<dyn FnOnce(&mut serde_json::Value)>)> = vec![
        ("no event's", Box::new(|v| v["variants"]["focus"] = v["variants"]["glitch"].clone())),
        ("no event's", Box::new(|v| v["variants"]["Glitch"] = v["variants"]["glitch"].clone())),
        ("\"as\" must name", Box::new(|v| v["variants"]["glitch"]["as"] = "shake".into())),
        ("\"as\" must name", Box::new(|v| v["variants"]["glitch"].as_object_mut().unwrap().retain(|k, _| k != "as"))),
        ("one-shot event only", Box::new(|v| v["variants"]["glitch"]["as"] = "ambient".into())),
        ("one-shot event only", Box::new(|v| v["variants"]["glitch"]["as"] = "boot".into())),
    ];
    for (want, f) in cases {
        let got = with(f);
        assert!(got.as_ref().is_err_and(|e| e.contains(want)), "want {want:?}, got {got:?}");
    }
}

/// A scratch set folder of its own per case, gone when the case ends, also when it fails.
struct Folder(std::path::PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("scratch folder {} stays: {e}", self.0.display());
        }
    }
}

fn folder(name: &str, files: &[(&str, &[u8])]) -> Folder {
    let dir = std::env::temp_dir().join(format!("bitscomp-animset-{}-{name}", std::process::id()));
    let set = dir.join("probe");
    std::fs::create_dir_all(&set).expect("scratch folder");
    for (f, bytes) in files {
        std::fs::write(set.join(f), bytes).expect("scratch file");
    }
    Folder(dir)
}

const ONE: &[u8] = br#"{"v":1,"id":"probe","name_de":"Probe","name_en":"Probe","accent":"theme",
  "events":{"ambient":{"shader":"a.frag"},"boot":{"shader":"a.frag","ms":600,"curve":"rise"}}}"#;

/// Spec §3 (refused whole): red if a missing, non-ASCII or too big shader lets its set through unnamed.
#[test]
fn a_set_is_read_whole_or_refused_with_the_file_that_failed() {
    let body: &[u8] = b"void main() { gl_FragColor = vec4(0.0); }\n";
    let dir = folder("whole", &[("set.json", ONE), ("a.frag", body)]);
    let set = load::read(&dir.0, "probe", 7).expect("a good set");
    assert_eq!((set.tag, set.id.as_str(), set.progs.len()), (7, "probe", 2));
    assert_eq!(set.event(Event::Boot).map(|i| set.progs[i].def.ms), Some(600));
    assert!(set.event(Event::WindowOpen).is_none(), "an event the set leaves out has no program");
    let boot = &set.progs[set.event(Event::Boot).unwrap()];
    assert!(
        boot.source.starts_with("#define EVENT_BOOT\n")
            && boot.source.contains("uniform vec2 R;")
            && boot.source.ends_with("gl_FragColor = vec4(0.0); }\n\n"),
        "the prelude, then the file"
    );
    assert_eq!(load::folders(&dir.0), Ok(vec!["probe".to_string()]));

    let dir = folder("nofile", &[("set.json", ONE)]);
    assert!(load::read(&dir.0, "probe", 1).is_err_and(|e| e.starts_with("a.frag:")), "a missing shader names itself");

    let dir = folder("ascii", &[("set.json", ONE), ("a.frag", "void main() {} // ü\n".as_bytes())]);
    assert!(load::read(&dir.0, "probe", 1).is_err_and(|e| e.contains("not printable ASCII")));

    let big = vec![b' '; super::manifest::SHADER_MOST + 1];
    let dir = folder("big", &[("set.json", ONE), ("a.frag", &big)]);
    assert!(load::read(&dir.0, "probe", 1).is_err_and(|e| e.contains("at most")));

    let dir = folder("nojson", &[("a.frag", body)]);
    assert!(load::read(&dir.0, "probe", 1).is_err_and(|e| e.starts_with("set.json:")));
}

/// A-4, spec 7.5: red if `parts` defaults wrong or takes another event's part, a part twice, or a one-shot's.
#[test]
fn a_continuous_event_names_the_parts_it_draws_and_leaves_the_others_still() {
    use super::Part;
    let m = with(|_| {}).expect("the good set");
    assert_eq!(m.events[&Event::Ambient].parts, [Part::Ground, Part::Map, Part::Mark, Part::Headline], "all by default");
    assert_eq!(m.events[&Event::Assistant].parts, [Part::RingTop, Part::RingSide, Part::Feld]);
    assert!(m.events[&Event::Focus].parts.is_empty(), "a one-shot event has no parts");
    let m = with(|v| v["events"]["ambient"]["parts"] = serde_json::json!(["ground"])).expect("one part");
    assert_eq!(m.events[&Event::Ambient].parts, [Part::Ground], "mark, headline and map stay still");
    let m = with(|v| v["events"]["assistant"]["parts"] = serde_json::json!([])).expect("no part");
    assert!(m.events[&Event::Assistant].parts.is_empty());
    let cases: Vec<(&str, Box<dyn FnOnce(&mut serde_json::Value)>)> = vec![
        ("none of ground, map, mark, headline", Box::new(|v| v["events"]["ambient"]["parts"] = serde_json::json!(["ring-top"]))),
        ("none of ring-top, ring-side, feld", Box::new(|v| v["events"]["assistant"]["parts"] = serde_json::json!(["whole"]))),
        ("twice", Box::new(|v| v["events"]["ambient"]["parts"] = serde_json::json!(["map", "map"]))),
        ("is a list", Box::new(|v| v["events"]["ambient"]["parts"] = "ground".into())),
        ("only ambient and assistant", Box::new(|v| v["events"]["focus"]["parts"] = serde_json::json!([]))),
    ];
    for (want, f) in cases {
        let got = with(f);
        assert!(got.as_ref().is_err_and(|e| e.contains(want)), "want {want:?}, got {got:?}");
    }
}

/// Spec §3 GPU budget: red if a word that only contains u_win or u_new makes bitscomp build that picture.
#[test]
fn a_program_reads_only_the_pictures_its_file_names() {
    let files: &[(&str, &[u8])] = &[
        ("set.json", ONE),
        ("a.frag", b"// u_win_x and my_u_new are other words\nvoid main() { gl_FragColor = texture2D(u_old, v_coords); }\n"),
    ];
    let dir = folder("samples", files);
    let set = load::read(&dir.0, "probe", 1).expect("a good set");
    assert!(set.progs.iter().all(|p| p.samples == [false, true, false]), "u_old alone, by whole words");
}

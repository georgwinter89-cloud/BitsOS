//! Wave 70's join: the bar's item and the settings page against the real fritzd (its listener, loop and core; the
//! fake box behind it), read through bitscomp's own watch session; the page's requests go to fritzd as the command
//! thread sends them, one connection each. Red when the two ends of section 4.1 read a field differently. The
//! command thread's peer check is tv_link's own test: this host's kernel keeps no record that names /bin/fritzd.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fritz_fakebox::{BoxState, Dev, FakeBox};
use fritzd::core::{Config, Core, Now};
use smithay::reexports::calloop::channel::Channel;
use smithay::reexports::wayland_server::Display;
use svcevents::Events;

use super::tests::{new_app, tree_item};
use super::*;

const TV: &str = "AA:BB:CC:00:11:22";
const PID: u32 = 9;

fn login(password: &str) -> Option<fritzd::tr64::Login> {
    Some(fritzd::tr64::Login { user: "bitsos".into(), password: password.into() })
}

/// The fake box with the TV, fritzd serving it with the settings `cfg` holds, and a bitscomp watching fritzd.
struct Joint {
    dir: PathBuf,
    fake: FakeBox,
    path: PathBuf,
    cfg: Arc<Mutex<Config>>,
    fritzd: Sender<fritzd::serve::Msg>,
    looped: JoinHandle<()>,
    watch: JoinHandle<Option<String>>,
    _d: Display<App>,
    app: App,
    msgs: Channel<Msg>,
    cmds: Receiver<Cmd>,
}

impl Joint {
    fn start(name: &str, cfg: Config) -> Joint {
        Joint::with(name, cfg, false)
    }

    /// As `start`, with the box blocking the TV from the start (`blocked`).
    fn with(name: &str, cfg: Config, blocked: bool) -> Joint {
        use std::os::unix::fs::MetadataExt;
        let uid = std::fs::metadata("/proc/self").unwrap().uid();
        assert_eq!(uid, 1000, "the test runs as Georg's uid, the only one fritzd serves");
        let dir = std::env::temp_dir().join(format!("bitscomp-tv-{name}-{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).unwrap();
        }
        std::fs::create_dir_all(&dir).unwrap();
        let (cert, key) = fritz_fakebox::self_signed(&dir, "box");
        let tv = Dev {
            name: "Fernseher".into(),
            mac: TV.into(),
            ip: "192.168.100.30".into(),
            active: true,
            disallow: blocked,
        };
        let fake = FakeBox::start(
            "127.0.0.1:0",
            "127.0.0.1:0",
            &cert,
            &key,
            BoxState::new("bitsos", "geheim", vec![tv]),
            None,
        );
        let at = fake.http;
        let store = fritzd::grant::Store::open(&dir.join("state"));
        let core = Core::start(Events::capture("fritzd").0, store, Box::new(move || Ok(at)), cfg.clone(), Now::real());
        let path = dir.join("fritz.sock");
        let (tx, rx) = mpsc::channel();
        fritzd::serve::listen(&path, Events::capture("fritzd").0, tx.clone()).unwrap();
        let cfg = Arc::new(Mutex::new(cfg));
        let read = cfg.clone();
        let looped = std::thread::spawn(move || fritzd::run::run(core, rx, &|| read.lock().unwrap().clone()));
        let (d, app, cmds) = new_app("buehne");
        let (btx, msgs) = smithay::reexports::calloop::channel::channel::<Msg>();
        let s = std::os::unix::net::UnixStream::connect(&path).unwrap();
        let watch = std::thread::spawn(move || crate::tv_link::session(s, 1, &btx).ok());
        Joint { dir, fake, path, cfg, fritzd: tx, looped, watch, _d: d, app, msgs, cmds }
    }

    /// A request line to fritzd and its answer line, on a connection of its own.
    fn ask(&self, line: &str) -> mcpreg::Json {
        use std::io::{BufRead, BufReader, Write};
        let s = std::os::unix::net::UnixStream::connect(&self.path).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        (&s).write_all(line.as_bytes()).unwrap();
        let mut a = String::new();
        BufReader::new(&s).read_line(&mut a).unwrap();
        mcpreg::Json::parse(a.trim()).unwrap_or_else(|e| panic!("{e}: {a:?}"))
    }

    /// Hands the watch session's messages to bitscomp until `done` holds.
    fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        // A guard against hanging, not a measure: fritzd answers the fake box on loopback in milliseconds.
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            while let Ok(m) = self.msgs.try_recv() {
                self.app.tv_msg(m);
            }
            if done(&self.app) {
                return;
            }
            assert!(Instant::now() < end, "{what}: the tree's item is {:?}", tree_item(&self.app).map(|e| e.value));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Until the item's value in the desktop's tree is `want`.
    fn follow(&mut self, want: &str) {
        self.until(want, |app| tree_item(app).and_then(|e| e.value).as_deref() == Some(want));
    }

    /// bitscomp's queued requests (the page's, the list's `looking`) sent to fritzd, their answers handed to
    /// bitscomp; which they were.
    fn answer_page(&mut self) -> Vec<Op> {
        let cmds: Vec<Cmd> = self.cmds.try_iter().collect();
        for c in &cmds {
            let a = tv::answer(&self.ask(&c.line));
            self.app.tv_msg(Msg::Answer(c.op, a));
        }
        cmds.iter().map(|c| c.op).collect()
    }

    fn end(self) {
        self.fritzd.send(fritzd::serve::Msg::Term).unwrap();
        self.looped.join().unwrap();
        let why = self.watch.join().unwrap().expect("the bar's loop is there");
        assert!(why.contains("closed"), "fritzd's end ends the watch: {why}");
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}

/// After a block and a free sent as tv.rs writes them, the desktop's tree ("Obere Leiste") names what the box
/// confirmed.
#[test]
fn the_item_follows_the_real_fritzd() {
    let mut j = Joint::start("follows", Config { login: login("geheim"), tv: Some(TV.into()), problem: None });
    j.follow("TV frei");

    assert!(tv::answer(&j.ask(&tv::request("block"))).is_ok());
    assert!(j.fake.dev(TV).disallow, "the box blocks the TV");
    j.follow("TV gesperrt");

    let until = crate::status::epoch_secs() + 3600;
    let a = tv::answer(&j.ask(&tv::free(Some(until))));
    assert!(a.is_ok(), "{a:?}");
    assert!(!j.fake.dev(TV).disallow, "the box frees the TV");
    let freed = format!("TV frei bis {}", j.app.install_hm(until));
    j.follow(&freed);

    assert!(tv::answer(&j.ask(&tv::free(None))).is_ok());
    j.follow("TV frei");
    j.end();
}

/// Set up with a password the box refuses, fritzd has never named the TV: the bar shows the grey item with the
/// box's refusal in its tooltip, not no item (red when bitscomp takes a state without a TV for "not set up").
#[test]
fn a_refused_login_shows_the_grey_item() {
    let mut j = Joint::start("refused", Config { login: login("falsch"), tv: Some(TV.into()), problem: None });
    j.follow(tv::GREY);
    let e = tree_item(&j.app).expect("the grey item");
    let tip = e.children.iter().find(|c| c.name == "Hinweis").and_then(|c| c.value.clone()).unwrap_or_default();
    assert!(tip.contains("Anmeldung abgelehnt") && tip.ends_with("Zuletzt bestätigter Stand: noch keiner."), "{tip}");
    assert!(!j.fake.dev(TV).disallow);
    j.end();
}

/// Georg's first set-up: the page is open before any login, so fritzd answers "nicht eingerichtet"; the login
/// stored while no TV is chosen leaves fritzd's state as it was, yet the page asks again once fritzd took it and
/// then lists the box's devices to choose the TV from (red when the page waits for "Neu abfragen").
#[test]
fn a_login_stored_on_the_open_page_brings_the_devices() {
    let mut j = Joint::start("first-login", Config::default());
    j.until("fritzd's first line", |app| app.tv.state.is_some());
    j.app.pages.by_pid.insert(PID, crate::page_app::PageState::new(crate::tv_page::ADDRESS));
    j.app.tvp_opened();
    assert_eq!(j.answer_page(), [Op::Devices, Op::Probe]);
    let not_set_up = j.app.tv.page.devices.clone();
    assert!(matches!(&not_set_up, Some(Err(e)) if e.contains("nicht eingerichtet")), "{not_set_up:?}");

    *j.cfg.lock().unwrap() = Config { login: login("geheim"), tv: None, problem: None };
    j.fritzd.send(fritzd::serve::Msg::Settings).unwrap();
    // Asking again empties the page's answers until fritzd's come.
    j.until("the page asks again", |app| app.tv.page.devices.is_none());
    assert_eq!(j.answer_page(), [Op::Devices, Op::Probe]);
    let macs = j.app.tv.page.devices.clone().map(|d| d.map(|v| v.into_iter().map(|d| d.mac).collect::<Vec<_>>()));
    assert_eq!(macs, Some(Ok(vec![TV.to_string()])), "the box's devices with the new login");
    assert!(tree_item(&j.app).is_none(), "no TV chosen yet: no item");
    j.end();
}

/// With the list open, a free made in the box's own page reaches the tree's item within fritzd's 5 s poll, not its
/// 60 s one (spec 4.3): the list's `looking` goes to the real fritzd as the command thread sends it. Red when the
/// open list does not tell fritzd, or fritzd does not poll faster for it.
#[test]
fn the_open_list_follows_the_box_within_seconds() {
    let mut j = Joint::with("looking", Config { login: login("geheim"), tv: Some(TV.into()), problem: None }, true);
    j.follow("TV gesperrt");
    j.app.spot_act(Spot::Chrome(C::Tv));
    assert!(j.app.tv.list_open);
    j.fake.st.lock().unwrap().devs[0].disallow = false;
    // fritzd's last read was at its start; with the list open the next comes 5 s after it (60 s without).
    let end = Instant::now() + Duration::from_secs(20);
    let mut sent = Vec::new();
    loop {
        j.app.tv_tick(crate::pacer::now());
        sent.extend(j.answer_page());
        while let Ok(m) = j.msgs.try_recv() {
            j.app.tv_msg(m);
        }
        if tree_item(&j.app).and_then(|e| e.value).as_deref() == Some("TV frei") {
            break;
        }
        assert!(Instant::now() < end, "the box's free did not reach the open list; sent {sent:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!sent.is_empty() && sent.iter().all(|o| *o == Op::Looking), "{sent:?}");
    assert!(!j.app.tv.list_open, "freed in the box: the list goes");
    j.end();
}

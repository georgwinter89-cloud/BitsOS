//! Wave 62's join: one file request end to end, as a program makes it. The own D-Bus client (portald-client) asks
//! the real portald on a bus of its own; portald's line reaches bitscomp's end of the dialog line, which finds the
//! program's window by the client's pid; the file view's process in dialog mode gets the request the way
//! `dialog_turn` hands it over, in the look of the window's room; Enter in its name field answers the suggested
//! name (a Windows room), Esc cancels (a BitsOS room); the client gets Response 0 with the file's URI, or 1.
//!
//! Two parts are the test's own, each for a reason: portald's connection is accepted here and given to
//! `dialog_link` (the accepted path), because `judge` refuses every peer on Linux, which keeps no SO_PEERSEC record
//! (`only_portald_of_the_session_may_ask` holds the judgement); and the dialog's process is the rig's thread, as in
//! DV's tests, because the host has no `bitscomp page` to start.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use super::*;
use crate::files_dialog_desk::{Running, request_of};
use crate::files_page::proc_tests::{Rig, folder};
use crate::wl_test_client::Client;

const KEY_ENTER: u32 = 28;
const KEY_ESC: u32 = 1;
const NAME: &str = "neu.txt";
const PROGRAM: &str = "org.example.Brief";

/// portald's binaries, built once in the folder the gate's "portald tests" step builds them in.
fn portald_bins() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().expect("the repo");
        let target = root.join("target/portald-test");
        let st = Command::new("cargo")
            .current_dir(root.join("user/services/portald"))
            .env_remove("RUSTUP_TOOLCHAIN")
            .env("CARGO_TARGET_DIR", &target)
            .args(["build", "--offline", "--locked", "--bins"])
            .status()
            .expect("cargo starts");
        assert!(st.success(), "portald's binaries did not build: {st}");
        target.join("debug")
    })
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A child's output, line by line (`all` keeps them for the failure's message).
fn lines(r: impl std::io::Read + Send + 'static, all: Arc<Mutex<Vec<String>>>) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(r).lines().map_while(Result::ok) {
            all.lock().unwrap().push(l.clone());
            if tx.send(l).is_err() {
                return;
            }
        }
    });
    rx
}

/// The asking program's own window (its client's pid is the program's), mapped in the rig, kept until `done`.
fn program_window(r: &mut Rig, pid: u32) -> (mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    r.d.handle().insert_client(ours, std::sync::Arc::new(crate::ClientState { pid: pid as i32, ..Default::default() })).unwrap();
    let (done, wait) = mpsc::channel::<()>();
    let t = std::thread::spawn(move || {
        let mut c = Client::new(theirs);
        let w = c.window(0, None);
        w.top.as_ref().expect("a toplevel").set_app_id(PROGRAM.into());
        c.rt().expect("initial commit");
        c.map(&w);
        c.rt().expect("mapped");
        let _ = wait.recv();
    });
    r.until("the program's window", |app, _| app.all_windows().iter().any(|w| app.pid_of(w) == pid as i32), |b| *b);
    (done, t)
}

/// A program's file request goes from the own D-Bus client through portald and bitscomp to the dialog and back.
#[test]
fn a_programs_file_request_goes_through_portald_to_the_dialog_and_back() {
    let bins = portald_bins();
    let dir = folder("dialog-e2e");
    std::fs::write(dir.join("alt.txt"), b"x").unwrap();
    let shown = dir.display().to_string();
    assert!(shown.bytes().all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b)), "a folder whose URI needs no escapes: {shown}");
    // Short: a unix socket path has about a hundred bytes.
    let run = PathBuf::from(format!("/tmp/pde-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&run);
    std::fs::create_dir_all(&run).unwrap();
    let desk = run.join("desk");
    let listener = UnixListener::bind(&desk).unwrap();
    listener.set_nonblocking(true).unwrap();
    let bus = run.join("s/bus");
    let said = Arc::new(Mutex::new(Vec::new()));
    let mut p = Command::new(bins.join("portald"))
        .args(["serve", "--bus"])
        .arg(&bus)
        .arg("--desk")
        .arg(&desk)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("portald starts");
    let _events = lines(p.stderr.take().unwrap(), said.clone());
    let _portald = Kill(p);
    let end = Instant::now() + Duration::from_secs(20);
    while !bus.exists() {
        assert!(Instant::now() < end, "portald's bus did not come: {:?}", said.lock().unwrap());
        std::thread::sleep(Duration::from_millis(20));
    }
    let addr = format!("unix:path={}", bus.display());
    let rounds = [(RoomKind::Windows, KEY_ENTER, 0, vec![format!("file://{shown}/{NAME}")]), (RoomKind::BitsOs, KEY_ESC, 1, Vec::new())];
    for (kind, key, code, uris) in rounds {
        // The dialog's process in the look dialog_open would start it in: its room's kind.
        let mut r = Rig::start_as(kind, String::new(), &dir, true);
        let active = r.app.desk.active;
        r.app.desk.kinds[active] = kind;
        r.until("the dialog's window", |app, me| app.all_windows().iter().any(|w| app.page_pid(w) == Some(me)), |b| *b);
        let h = r.ev.handle();
        r.app.dialogs.handle = Some(h.clone());
        let mut c = Command::new(bins.join("portald-client")).arg(&addr).args(["save", &shown, NAME]).stdout(Stdio::piped()).spawn().expect("the client starts");
        let out = lines(c.stdout.take().unwrap(), said.clone());
        let client = Kill(c);
        let pid = client.0.id();
        let (done, program) = program_window(&mut r, pid);
        r.focus();
        // portald's connection for this request, given to bitscomp's accepted path.
        let s = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < r.end, "portald did not connect: {:?}", said.lock().unwrap());
                    r.turn();
                }
                Err(e) => panic!("accept: {e}"),
            }
        };
        r.app.dialog_link(&h, s);
        r.until("the request", |app, _| app.dialogs.asks.len(), |n| *n == 1);
        let ask = r.app.dialogs.asks.pop_front().unwrap();
        assert_eq!(r.app.pid_of(&ask.window), pid as i32, "the asking program's own window");
        assert_eq!((ask.method, ask.parented, ask.room, ask.kind), (portal_ask::Method::SaveFile, false, active, kind));
        assert_eq!((ask.opts.current_name.as_deref(), ask.opts.current_folder.as_deref()), (Some(NAME), Some(dir.as_path())), "portald's line, read whole");
        // As dialog_turn hands it to the dialog's process (here the rig's).
        let req = request_of(&ask);
        assert_eq!(req.program, PROGRAM, "the dialog remembers its folder for the program's app id");
        let me = r.me;
        r.app.files.dialogs.push(Running { id: ask.id, pid: me, req, parent: ask.window.clone(), room: ask.room, placed: true });
        r.app.dialog_greet(me);
        r.until("the dialog's foot", |app, me| app.files_dialog_look(me).map(|d| d.name.1.text.clone()), |t| t.as_deref() == Some(NAME));
        r.key(key);
        let got = loop {
            if let Ok(l) = out.try_recv()
                && l.contains("\"response\"")
            {
                break l;
            }
            assert!(Instant::now() < r.end, "no Response at the client: {:?}", said.lock().unwrap());
            r.turn();
        };
        let v: serde_json::Value = serde_json::from_str(&got).unwrap();
        assert_eq!(v["code"], code, "{got}");
        assert_eq!(v["results"]["uris"], serde_json::json!(uris), "{got}");
        assert_eq!(v["results"]["keys"], serde_json::json!(["uris"]), "no choices or filter were asked, none answered: {got}");
        assert!(r.app.files.dialogs.is_empty() && r.app.dialogs.asks.is_empty(), "the request is done on bitscomp's side");
        while !r.view.is_finished() {
            assert!(Instant::now() < r.end, "the dialog did not end with its answer");
            r.turn();
        }
        drop(done);
        while !program.is_finished() {
            r.turn();
        }
        assert_eq!(r.view.join().unwrap(), Ok(()));
        let mut client = client;
        assert!(client.0.wait().unwrap().success(), "the client: {:?}", said.lock().unwrap());
    }
    let _ = std::fs::remove_dir_all(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

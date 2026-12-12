//! Host tests: the request and answer lines, what may be ejected, who may ask (with a kernel that keeps the record
//! of connect and one that does not), and a real connection to the handler and the client.

use crate::peer::{FILE_VIEW_EXE, Procs, Refused, Socket, seen};
use crate::serve::{accepted, answer, kernel_answer, one, write_kernel};
use crate::target::{Bad, check};
use crate::{Answer, request, say};
use std::cell::Cell;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use usys::label::Runs;

/// The protocol's request and answer lines read back as written; anything else is not understood.
#[test]
fn request_and_answer_lines() {
    assert_eq!(request("eject /media/Mein Stick\n"), Some("/media/Mein Stick"));
    assert_eq!(request("eject \n"), None);
    assert_eq!(request("mount /media/x\n"), None);
    assert_eq!(request("eject /media/a\0b"), None);
    for a in [Answer::yes(say::SAFE), Answer::no(say::BUSY)] {
        assert_eq!(Answer::parse(&format!("{}\n", a.line())), Some(a));
    }
    assert_eq!(Answer::parse("vielleicht so"), None);
}

const TABLE: &str = "\
1 0 0:1 / / rw - tmpfs rootfs rw
20 1 8:0 / /boot rw - vfat /dev/msd0 rw
21 1 253:0 / /data rw - ext4 /dev/mapper/data rw
30 1 8:17 / /media/Mein\\040Stick rw - vfat /dev/msd1p1 rw,uid=1000,gid=1000
31 1 8:33 / /media/over rw - vfat /dev/msd2 rw
32 1 0:41 / /media/over rw - tmpfs tmpfs rw
33 1 259:1 / /media/platte rw - ext4 /dev/nvme0n1p3 rw
34 1 8:17 /Fotos /media/bind rw - vfat /dev/msd1p1 rw
35 1 8:49 / /media/fremd rw - vfat /dev/msd3 rw
";
const STICKS: &str = "/media/Mein Stick\n/media/over\n/media/bind\n";

/// Only a stick the kernel mounted below /media is ejected: other mounts, binds and paths are refused.
#[test]
fn only_a_stick_below_media_the_kernel_mounted() {
    let m = laufwerke::parse_mountinfo(TABLE.as_bytes()).unwrap();
    let c = |p: &str| check(p, &m, STICKS);
    assert_eq!(c("/media/Mein Stick"), Ok(()));
    for p in ["/boot", "/data", "/", "/media", "/media/", "/media/.", "/media/..", "/media/../boot", "/media/Mein Stick/Ordner", "media/Mein Stick", "/media/Mein Stick/"] {
        assert_eq!(c(p), Err(Bad::NotBelowMedia), "{p}");
    }
    assert_eq!(c("/media/fehlt"), Err(Bad::NotMounted));
    assert_eq!(c("/media/over"), Err(Bad::NotMounted), "something else is mounted over the stick");
    assert_eq!(c("/media/platte"), Err(Bad::NotMounted), "an ext4 disk is no stick");
    assert_eq!(c("/media/bind"), Err(Bad::NotMounted), "a bind of a folder is not the stick's mount");
    assert_eq!(c("/media/fremd"), Err(Bad::NotAStick), "a vfat the kernel did not mount as a stick");
}

/// The kernel's eject decides, and each of its answers (done, busy, already, gone, refused) becomes a plain sentence.
#[test]
fn the_kernel_decides_and_its_answer_is_said_plainly() {
    let asked = Cell::new(0);
    let busy = |p: &str| {
        assert_eq!(p, "/media/Mein Stick");
        asked.set(asked.get() + 1);
        Err(std::io::Error::from_raw_os_error(16))
    };
    let (a, fields) = answer("eject /media/Mein Stick\n", TABLE.as_bytes(), STICKS, &busy);
    assert_eq!((a, asked.get()), (Answer::no(say::BUSY), 1));
    assert!(fields.contains("errno=16"), "{fields}");
    let (a, _) = answer("eject /media/Mein Stick\n", TABLE.as_bytes(), STICKS, &|_| Ok(()));
    assert_eq!(a, Answer::yes(say::SAFE));
    // A refused target never reaches the kernel.
    let never = |_: &str| -> std::io::Result<()> { panic!("the kernel was asked") };
    assert_eq!(answer("eject /boot\n", TABLE.as_bytes(), STICKS, &never).0, Answer::no(say::NOT_A_STICK));
    assert_eq!(answer("eject /media/fremd\n", TABLE.as_bytes(), STICKS, &never).0, Answer::no(say::NOT_A_STICK));
    assert_eq!(answer("auswerfen\n", TABLE.as_bytes(), STICKS, &never).0, Answer::no(say::NOT_UNDERSTOOD));
    assert!(!answer("eject /media/Mein Stick\n", b"kaputt\n", STICKS, &never).0.ok, "an unreadable mount table");
    for (errno, text) in [(5, say::UNSAFE), (19, say::GONE), (114, say::ALREADY), (1, say::NOT_A_STICK), (2, say::NOT_A_STICK), (22, say::NOT_A_STICK)] {
        assert_eq!(kernel_answer(Err(std::io::Error::from_raw_os_error(errno))), Answer::no(text), "errno {errno}");
    }
}

/// A socket whose kernel answers as given.
struct Sock {
    cred: Option<(u32, u32)>,
    label: Option<&'static [u8]>,
}

impl Socket for Sock {
    fn cred(&self) -> Option<(u32, u32)> {
        self.cred
    }
    fn label(&self) -> usys::SysResult<Option<Vec<u8>>> {
        Ok(self.label.map(<[u8]>::to_vec))
    }
}

/// `/proc` as given; `starts` are the start times answered one after another (the last one repeats), `exes` the
/// programs (likewise).
struct Fake {
    starts: Vec<u64>,
    exes: Vec<&'static str>,
    argv: &'static [u8],
    native: bool,
    n_start: Cell<usize>,
    n_exe: Cell<usize>,
}

fn next<T: Copy>(v: &[T], n: &Cell<usize>) -> T {
    let i = n.get().min(v.len() - 1);
    n.set(n.get() + 1);
    v[i]
}

impl Procs for Fake {
    fn start(&self, _: u32) -> Option<u64> {
        Some(next(&self.starts, &self.n_start))
    }
    fn runs(&self, _: u32) -> Option<Runs> {
        Some(Runs { path: next(&self.exes, &self.n_exe).into(), dev: 3, ino: 42 })
    }
    fn cmdline(&self, _: u32) -> Option<Vec<u8>> {
        Some(self.argv.to_vec())
    }
    fn native(&self, _: u32) -> bool {
        self.native
    }
}

const VIEW_ARGV: &[u8] = b"/boot/BITSOS2/bin/bitscomp\0page\0dateien\0bitsos\0/data/home/1000\0";
const RECORD: &[u8] = b"bitsos:program:2:0:init:3:42:/boot/BITSOS2/bin/bitscomp";

fn procs(argv: &'static [u8]) -> Fake {
    Fake { starts: vec![100], exes: vec![FILE_VIEW_EXE], argv, native: true, n_start: Cell::new(0), n_exe: Cell::new(0) }
}

/// Both bitscomp and other programs are files the test's file system knows (dev 3, ino 42 at every path).
fn at(_: &str) -> Option<(u64, u64)> {
    Some((3, 42))
}

fn ask(s: Sock, p: &Fake) -> Result<u32, Refused> {
    // Both steps as serve takes them: the memory-only check on the accept thread, then the file check.
    seen(&s, p)?.settle(&at)
}

/// Only the file view's own process (uid 1000, bitscomp page dateien, bitseject's namespaces) may ask.
#[test]
fn only_the_file_view_s_own_process_may_ask() {
    let view = || Sock { cred: Some((7, 1000)), label: Some(RECORD) };
    assert_eq!(ask(view(), &procs(VIEW_ARGV)), Ok(7));
    // The same file as the compositor, another page of it.
    assert_eq!(ask(view(), &procs(b"/boot/BITSOS2/bin/bitscomp\0")), Err(Refused::NotItsPage), "the compositor");
    assert_eq!(ask(view(), &procs(b"/boot/BITSOS2/bin/bitscomp\0page\0einstellungen\0")), Err(Refused::NotItsPage));
    assert_eq!(ask(view(), &procs(b"/boot/BITSOS2/bin/bitscomp\0dateien\0page\0")), Err(Refused::NotItsPage));
    // The right program as another user, root too.
    for uid in [0, 1001] {
        assert_eq!(ask(Sock { cred: Some((7, uid)), label: Some(RECORD) }, &procs(VIEW_ARGV)), Err(Refused::NotThePerson(uid)));
    }
    // Another program with the file view's words.
    let other = Sock { cred: Some((7, 1000)), label: Some(b"bitsos:program:2:0:init:3:42:/bin/busybox") };
    assert_eq!(ask(other, &procs(VIEW_ARGV)), Err(Refused::NotTheFileView("/bin/busybox".into())));
    // bitscomp started in a namespace somebody made, or another file at bitscomp's path: nobody.
    assert_eq!(ask(Sock { cred: Some((7, 1000)), label: Some(b"bitsos:program:2:0:own:3:42:/boot/BITSOS2/bin/bitscomp") }, &procs(VIEW_ARGV)), Err(Refused::Untold));
    assert_eq!(ask(Sock { cred: Some((7, 1000)), label: Some(b"bitsos:program:2:0:init:3:43:/boot/BITSOS2/bin/bitscomp") }, &procs(VIEW_ARGV)), Err(Refused::Untold));
    // A label the kernel could not give: nobody, never what `/proc` says the pid runs.
    struct Unasked;
    impl Socket for Unasked {
        fn cred(&self) -> Option<(u32, u32)> {
            Some((7, 1000))
        }
        fn label(&self) -> usys::SysResult<Option<Vec<u8>>> {
            Err(usys::EINVAL)
        }
    }
    assert_eq!(seen(&Unasked, &procs(VIEW_ARGV)).map(|_| ()), Err(Refused::Untold));
    // No peer at all.
    assert_eq!(ask(Sock { cred: None, label: Some(RECORD) }, &procs(VIEW_ARGV)), Err(Refused::NoPeer));
    // A process whose mount namespace is not bitseject's (a room).
    assert_eq!(ask(view(), &Fake { native: false, ..procs(VIEW_ARGV) }), Err(Refused::Apart));
}

/// A caller whose pid changed hands or programs between connect and the check is nobody: refused.
#[test]
fn a_pid_that_changes_hands_or_programs_names_nobody() {
    let view = || Sock { cred: Some((7, 1000)), label: Some(RECORD) };
    // Another process got the pid while the argv was read (its start time differs).
    assert_eq!(ask(view(), &Fake { starts: vec![100, 900], ..procs(VIEW_ARGV) }), Err(Refused::Changed));
    // It exec'ed another program after its connect (the record says bitscomp, /proc says otherwise by now).
    assert_eq!(ask(view(), &Fake { exes: vec!["/bin/busybox"], ..procs(VIEW_ARGV) }), Err(Refused::Changed));
    // Without a record (Linux), /proc is asked: the file view as it runs now, and a stranger.
    assert_eq!(ask(Sock { cred: Some((7, 1000)), label: None }, &procs(VIEW_ARGV)), Ok(7));
    assert_eq!(ask(Sock { cred: Some((7, 1000)), label: None }, &Fake { exes: vec!["/tmp/x"], ..procs(VIEW_ARGV) }), Err(Refused::NotTheFileView("/tmp/x".into())));
}

/// A real connection to the handler: this test's program is no file view, so it is refused, and the refusal is
/// its event; the request never reaches the kernel's attribute (which the host does not have).
#[test]
fn a_real_peer_that_is_not_the_file_view_is_refused() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let (ev, lines) = svcevents::Events::capture("bitseject");
    let t = std::thread::spawn(move || {
        if let Some(seen) = accepted(&theirs, &ev) {
            one(theirs, seen, &ev);
        }
    });
    let mut w = &ours;
    w.write_all(b"eject /media/Mein Stick\n").unwrap();
    let mut line = String::new();
    BufReader::new(&ours).read_line(&mut line).unwrap();
    t.join().unwrap();
    assert_eq!(Answer::parse(&line), Some(Answer::no(say::NOT_YOU)));
    let lines = lines.lock().unwrap();
    // Not the person (a runner of another uid), or the person's program that is not bitscomp.
    assert!(lines.iter().any(|l| l.starts_with("bitseject refused ") && (l.contains("program") || l.contains("uid "))), "{lines:?}");
}

/// The writer of the kernel's attribute: the mount point goes in as it is (the kernel drops a trailing newline
/// itself), and the errno of the open or write comes back as the answer says it.
#[test]
fn the_kernel_attribute_is_written_and_its_errno_read() {
    let dir = std::env::temp_dir().join(format!("bitseject-attr-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let attr = dir.join("eject");
    std::fs::write(&attr, b"").unwrap();
    write_kernel(&attr, "/media/Mein Stick").unwrap();
    assert_eq!(std::fs::read(&attr).unwrap(), b"/media/Mein Stick");
    let e = write_kernel(&dir, "/media/x").unwrap_err();
    assert_eq!(e.raw_os_error(), Some(21), "a directory: EISDIR");
    assert_eq!(kernel_answer(Err(e)), Answer::no("Auswerfen ging nicht (Fehler 21)."));
    assert_eq!(write_kernel(&dir.join("fehlt"), "/media/x").unwrap_err().raw_os_error(), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The accept thread's step asks no file system; the asker's thread's step asks it about both programs it saw:
/// the one at connect (another file there: nobody) and the one after the argv (another file there: changed).
#[test]
fn the_second_step_asks_the_file_system_about_both_programs() {
    let seen = || crate::peer::seen(&Sock { cred: Some((7, 1000)), label: Some(RECORD) }, &procs(VIEW_ARGV)).unwrap();
    let asked = Cell::new(0);
    let at = |p: &str| {
        asked.set(asked.get() + 1);
        (p == FILE_VIEW_EXE).then_some((3, 42))
    };
    assert_eq!(seen().settle(&at), Ok(7));
    assert_eq!(asked.get(), 2);
    assert_eq!(seen().settle(&|_| Some((3, 43))), Err(Refused::Untold));
    // The record named the file at connect; /proc names another file under the path by now.
    let now_other = Fake { exes: vec![FILE_VIEW_EXE], ..procs(VIEW_ARGV) };
    let s = crate::peer::seen(&Sock { cred: Some((7, 1000)), label: Some(b"bitsos:program:2:0:init:3:41:/boot/BITSOS2/bin/bitscomp") }, &now_other).unwrap();
    assert_eq!(s.settle(&|_| Some((3, 41))), Err(Refused::Changed));
}

/// The client: one line out, one answer back, and a plain sentence when nobody listens.
#[test]
fn the_client_asks_and_reads_one_answer() {
    let dir = std::env::temp_dir().join(format!("bitseject-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("eject.sock");
    let l = UnixListener::bind(&sock).unwrap();
    let t = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).unwrap();
        let mut w = &s;
        w.write_all(format!("{}\n", Answer::yes(say::SAFE).line()).as_bytes()).unwrap();
        line
    });
    let a = crate::client::ask_at(&sock, std::path::Path::new("/media/Mein Stick")).unwrap();
    assert_eq!((a, t.join().unwrap()), (Answer::yes(say::SAFE), "eject /media/Mein Stick\n".to_string()));
    let e = crate::client::ask_at(&dir.join("fehlt.sock"), std::path::Path::new("/media/x")).unwrap_err();
    assert!(e.starts_with("Der Auswerf-Dienst ist nicht erreichbar"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

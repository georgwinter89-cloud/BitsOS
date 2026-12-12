//! PM-3: bitscomp as permd's confirmer. permd asks about a program („Brave möchte auf das Mikrofon zugreifen“)
//! on its own socket with the installer's protocol (`install_link`, `Peer::Permd`); the question is the
//! installer's overlay with three buttons (`AskDialog::for_perm`: Nie / Einmal / Immer, only real input
//! answers). One question at a time: while another one is shown, permd's waits unanswered (the kernel's deadline
//! decides). The answer goes back as `{"type":"perm","id","choice","input"}`; Esc and the dialog's end as an
//! answer no with the input it came from (permd keeps nothing then).

use std::os::unix::net::UnixStream;
use std::time::Duration;

use mcpreg::Json;

use crate::input::Origin;
use crate::install_dialog::AskDialog;
use crate::install_link::{self as link, FromInstaller, Msg};
use crate::state::App;

#[derive(Default)]
pub struct Perm {
    link: Option<(u64, UnixStream)>,
}

/// The answer line permd's confirm.rs reads (`perm_answer`).
pub fn choice_line(id: u64, choice: &str, input: &str) -> String {
    let mut t = Json::obj(vec![("type", Json::str("perm")), ("id", Json::Num(id as f64)), ("choice", Json::str(choice)), ("input", Json::str(input))]).to_string();
    t.push('\n');
    t
}

impl App {
    fn perm_note(&mut self, line: String) {
        self.install_note(format!("permd: {line}"));
    }

    fn perm_send(&mut self, line: &str) -> bool {
        let Some((_, w)) = self.perm.link.as_mut() else { return false };
        if link::send(w, line) {
            return true;
        }
        self.perm.link = None;
        self.perm_note("permd did not take a line within 200 ms: link dropped".into());
        false
    }

    pub fn perm_msg(&mut self, m: Msg) {
        match m {
            Msg::Up(n, w, how) => {
                self.perm.link = Some((n, w));
                self.perm_note(format!("connected (link {n}; {how})"));
            }
            Msg::Down(n, why) => {
                self.perm_note(format!("link {n} ended: {why}"));
                if self.perm.link.as_ref().is_some_and(|(k, _)| *k != n) {
                    return;
                }
                self.perm.link = None;
                if self.install.ask.as_ref().is_some_and(|a| a.perm) {
                    self.install.ask = None;
                    self.perm_note("its question closed: permd is gone (nothing answered)".into());
                    self.install_changed();
                }
            }
            Msg::Line(n, msg, len) => {
                if !self.perm.link.as_ref().is_some_and(|(k, _)| *k == n) {
                    return;
                }
                match msg {
                    Some(m) => self.perm_line(m),
                    None => self.perm_note(format!("a line of {len} bytes not understood, ignored")),
                }
            }
        }
    }

    fn perm_line(&mut self, m: FromInstaller) {
        match m {
            FromInstaller::Hello { version, .. } => self.perm_note(format!("hello version {version}")),
            FromInstaller::Ask { id, kind, title, text, timeout_ms } if kind == "perm" => {
                if let Some(shown) = self.install_asking() {
                    self.perm_note(format!("question {id} while {shown} is shown: left unanswered, its deadline decides"));
                    return;
                }
                self.perm_note(format!("asks {id} ({} s): {title}", timeout_ms.div_ceil(1000)));
                self.install_show(AskDialog::for_perm(id, title, text, crate::pacer::now(), Duration::from_millis(timeout_ms)));
            }
            FromInstaller::Cancel { id, reason } => {
                if self.install.ask.as_ref().is_some_and(|a| a.perm && a.id == id) {
                    self.install.ask = None;
                    self.perm_note(format!("question {id} cancelled: {reason}"));
                    self.install_changed();
                }
            }
            other => self.perm_note(format!("a line that is not permd's ignored: {other:?}")),
        }
    }

    /// Georg's answer to permd's question `id`: `choice` once/always/never, or None for Esc and the dialog's end
    /// (`input` None: nobody answered).
    pub(crate) fn perm_answer(&mut self, id: u64, choice: Option<&str>, input: Option<Origin>, how: &str) {
        let inp = input.map_or("none", Origin::name);
        let line = match choice {
            Some(c) => choice_line(id, c, inp),
            None => link::answer(id, false, inp),
        };
        let sent = self.perm_send(&line);
        let tail = if sent { "" } else { " (not delivered: no permd)" };
        let word = choice.unwrap_or("refused");
        match input {
            Some(Origin::Injected) => self.perm_note(format!("answer {id} {word} from injected input ({how}): sent as injected, so it is refused{tail}")),
            Some(i) => self.perm_note(format!("answer {id} {word} ({how}, {}){tail}", i.name())),
            None => self.perm_note(format!("answer {id} {word} ({how}, nobody answered){tail}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::input::keyboard::Keysym;
    use smithay::reexports::wayland_server::Display;
    use std::io::Read;

    /// A bitscomp state without a back end, linked to permd's end of a socket pair (and the installer's).
    fn linked() -> (Display<App>, App, UnixStream, UnixStream) {
        let d = Display::<App>::new().expect("display");
        let mut app = App::new(d.handle(), "pm-test".into(), (1280, 720));
        let (ours, theirs) = UnixStream::pair().unwrap();
        theirs.set_nonblocking(true).unwrap();
        app.perm_msg(Msg::Up(1, ours, "test".into()));
        let (iours, itheirs) = UnixStream::pair().unwrap();
        itheirs.set_nonblocking(true).unwrap();
        app.install_msg(Msg::Up(1, iours, "test".into()));
        (d, app, theirs, itheirs)
    }

    fn sent(p: &mut UnixStream) -> String {
        let mut b = vec![0u8; 4096];
        p.read(&mut b).map(|n| String::from_utf8_lossy(&b[..n]).into_owned()).unwrap_or_default()
    }

    fn question(id: u64) -> FromInstaller {
        FromInstaller::Ask { id, kind: "perm".into(), title: "Brave möchte auf das Mikrofon zugreifen".into(), text: "Programm: Brave".into(), timeout_ms: 30_000 }
    }

    fn armed(app: &mut App) {
        let a = app.install.ask.as_mut().unwrap();
        (a.seen_end, a.opened) = (true, Duration::ZERO);
    }

    /// The answers go to permd as its confirm.rs reads them; Immer by real keys, an injected Einmal marked, Esc
    /// and the dialog's end as no.
    #[test]
    fn permds_question_and_its_answers() {
        let (_d, mut app, mut p, mut i) = linked();
        app.perm_msg(Msg::Line(1, Some(question(4)), 0));
        assert!(app.install.ask.as_ref().is_some_and(|a| a.perm && a.id == 4 && a.title.starts_with("Brave möchte")));
        armed(&mut app);
        app.input_origin = Origin::Physical;
        app.install_key(Keysym::Tab);
        app.install_key(Keysym::Tab);
        app.install_key(Keysym::Return);
        assert_eq!(sent(&mut p), choice_line(4, "always", "physical"));
        assert!(app.install.ask.is_none());
        assert_eq!(sent(&mut i), "", "the installer heard nothing of it");
        app.perm_msg(Msg::Line(1, Some(question(5)), 0));
        armed(&mut app);
        app.input_origin = Origin::Injected;
        app.install_key(Keysym::Tab);
        app.install_key(Keysym::Return);
        assert_eq!(sent(&mut p), choice_line(5, "never", "injected"), "the injected Tab moved nothing");
        app.input_origin = Origin::Physical;
        app.perm_msg(Msg::Line(1, Some(question(6)), 0));
        app.install_key(Keysym::Escape);
        assert_eq!(sent(&mut p), link::answer(6, false, "physical"));
        app.perm_msg(Msg::Line(1, Some(question(7)), 0));
        let deadline = app.install.ask.as_ref().unwrap().deadline;
        app.install_tick(deadline);
        assert_eq!(sent(&mut p), link::answer(7, false, "none"));
        assert_eq!(choice_line(1, "once", "physical"), "{\"type\":\"perm\",\"id\":1,\"choice\":\"once\",\"input\":\"physical\"}\n");
    }

    /// One question at a time: permd's waits unanswered while the installer's is shown; its own cancel closes it;
    /// a lost link closes it unanswered; a line that is not permd's opens nothing.
    #[test]
    fn one_question_at_a_time_and_permds_cancel() {
        let (_d, mut app, mut p, _i) = linked();
        app.install_msg(Msg::Line(1, Some(FromInstaller::Ask { id: 1, kind: "reboot".into(), title: "Neu starten".into(), text: String::new(), timeout_ms: 60_000 }), 0));
        app.perm_msg(Msg::Line(1, Some(question(2)), 0));
        assert!(app.install.ask.as_ref().is_some_and(|a| a.id == 1 && !a.perm));
        assert_eq!(sent(&mut p), "", "permd's question is left to its deadline");
        app.install.ask = None;
        app.perm_msg(Msg::Line(1, Some(question(3)), 0));
        app.perm_msg(Msg::Line(1, Some(FromInstaller::Cancel { id: 9, reason: "x".into() }), 0));
        assert!(app.install.ask.is_some());
        app.perm_msg(Msg::Line(1, Some(FromInstaller::Cancel { id: 3, reason: "no answer in time".into() }), 0));
        assert!(app.install.ask.is_none());
        app.perm_msg(Msg::Line(1, Some(question(4)), 0));
        app.perm_msg(Msg::Down(1, "closed the connection".into()));
        assert!(app.install.ask.is_none() && app.perm.link.is_none());
        let (_d, mut app, _p, _i) = linked();
        app.perm_msg(Msg::Line(1, Some(FromInstaller::Ask { id: 5, kind: "reboot".into(), title: "t".into(), text: String::new(), timeout_ms: 5 }), 0));
        assert!(app.install.ask.is_none(), "permd's link asks only program questions");
    }
}

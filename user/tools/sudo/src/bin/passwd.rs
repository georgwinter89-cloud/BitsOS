//! /bin/passwd (set-uid root): changes the sudo password as Linux's passwd with pam_unix does (`passwd`, or
//! `passwd user`: the current one first, then the new one twice; root needs no current one). `passwd --first`
//! is init's first-start question on the text console (root only): the new password twice, plainly said, until one
//! is set here or on the desktop's page, three answers at most, and only from a terminal. The assistant's tree never
//! changes it. The current password counts in faillock's tally as sudo's does (Arch's passwd does not count there):
//! the password guards root, so a program that is not Georg gets no other way to guess it than sudo's three tries.
//! The words are those of Arch's passwd (shadow with PAM, pam_unix).
#![forbid(unsafe_code)]

use bitsinstall::auth::{self, Secret};
use std::process::ExitCode;
use sudo::faillock::{self, Verdict};
use sudo::msg::Lang;
use sudo::pass::{self, Got};
use sudo::{sys, users};

const FIRST_TEXT_DE: &str = "\nBitsOS braucht jetzt ein Passwort für sudo.\nMit ihm wirst du root: für Systemeinstellungen und Befehle, die nur root darf.\nClaude bekommt es nie. Du tippst es zweimal; man sieht beim Tippen nichts.\n\n";
const FIRST_TEXT_EN: &str = "\nBitsOS needs a password for sudo now.\nWith it you become root: for system settings and commands only root may run.\nClaude never gets it. Type it twice; nothing shows while you type.\n\n";

/// shadow's end after a refusal: pam_unix's own line (`why`), PAM's error, "password unchanged".
fn fail(lang: Lang, why: Option<&str>) -> ExitCode {
    if let Some(w) = why {
        eprintln!("{w}");
    }
    eprintln!("passwd: {}", lang.token_error());
    eprintln!("{}", lang.unchanged());
    ExitCode::from(1)
}

/// Why `new_twice` took no password.
enum Bad {
    /// An answer that can be given again (the two differ, an empty one, a prompt left alone).
    Answer(String),
    /// No terminal to ask on, or it cannot be read: asking again would only spin.
    Input(String),
}

/// The new password twice from the terminal (`read`); Ok(None): the question was given up (set elsewhere).
fn new_twice(lang: Lang, read: &dyn Fn(&str) -> Result<Option<Got>, String>) -> Result<Option<Secret>, Bad> {
    let first = match read(lang.new_password()).map_err(Bad::Input)? {
        Some(Got::Password(s)) => s,
        None => return Ok(None),
        Some(Got::NoTerminal) => return Err(Bad::Input(String::from(lang.terminal_required()))),
        Some(Got::Eof) | Some(Got::TimedOut) => return Err(Bad::Answer(String::from(lang.none_given()))),
    };
    if first.bytes().is_empty() {
        return Err(Bad::Answer(String::from(lang.none_given())));
    }
    let second = match read(lang.retype()).map_err(Bad::Input)? {
        Some(Got::Password(s)) => s,
        None => return Ok(None),
        Some(Got::NoTerminal) => return Err(Bad::Input(String::from(lang.terminal_required()))),
        Some(_) => return Err(Bad::Answer(String::from(lang.none_given()))),
    };
    if first != second {
        return Err(Bad::Answer(String::from(lang.mismatch())));
    }
    Ok(Some(first))
}

/// The boot stick is read-only until the kernel decided its identity (fs-fat): the question waits for it, at most
/// as long as the store waits for the stick (`auth::STICK_WAIT`), so a typed password is not refused for it.
fn wait_writable() {
    let end = std::time::Instant::now() + auth::STICK_WAIT;
    while !sys::writable("/boot/BITSOS2") && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn first(lang: Lang) -> ExitCode {
    wait_writable();
    let keep = auth::on_stick();
    let set = || matches!(auth::stored(&auth::on_stick()), Ok(Some(_)));
    for _ in 0..sudo::TRIES {
        match auth::stored(&keep) {
            Ok(Some(_)) => return ExitCode::SUCCESS,
            Ok(None) => {}
            Err(why) => return fail(lang, Some(&format!("passwd: {why}"))),
        }
        print!("{}", if lang.de { FIRST_TEXT_DE } else { FIRST_TEXT_EN });
        let read = |p: &str| pass::from_console(p, &set);
        match new_twice(lang, &read) {
            Ok(None) => {
                println!("{}", if lang.de { "Das Passwort wurde auf dem Desktop festgelegt." } else { "The password was set on the desktop." });
                return ExitCode::SUCCESS;
            }
            Ok(Some(secret)) => match auth::set_first(&keep, &secret, bitsinstall::hub::unix_now()) {
                Ok(()) | Err(auth::NotSet::Exists) => {
                    println!("{}", lang.updated());
                    return ExitCode::SUCCESS;
                }
                Err(e) => println!("passwd: {}", e.text()),
            },
            Err(Bad::Answer(why)) => println!("{why}"),
            Err(Bad::Input(why)) => return fail(lang, Some(&format!("passwd: {why}"))),
        }
    }
    println!("{}", if lang.de { FIRST_LATER_DE } else { FIRST_LATER_EN });
    fail(lang, None)
}

const FIRST_LATER_DE: &str = "\nKein Passwort festgelegt. BitsOS fragt beim nächsten Start wieder (oder auf dem Desktop).\n";
const FIRST_LATER_EN: &str = "\nNo password set. BitsOS asks again at the next start (or on the desktop).\n";

/// The account `args` names, as shadow's passwd decides it: Err(exit) after its words.
fn account(lang: Lang, args: &[String], ruid: u32) -> Result<String, ExitCode> {
    let text = std::fs::read_to_string(sudo::PASSWD).map_err(|e| fail(lang, Some(&format!("passwd: {}: {e}", sudo::PASSWD))))?;
    let all = users::parse_passwd(&text);
    let name = match args {
        [] => match all.iter().find(|u| u.uid == ruid) {
            Some(u) => u.name.clone(),
            None => return Err(fail(lang, Some("passwd: you do not exist in the passwd database"))),
        },
        [a] => a.clone(),
        _ => {
            eprintln!("Usage: passwd [user]");
            return Err(ExitCode::from(1));
        }
    };
    let Some(entry) = all.iter().find(|u| u.name == name) else {
        eprintln!("{}", lang.no_such_user(&name));
        return Err(ExitCode::from(1));
    };
    if ruid != 0 && entry.uid != ruid {
        eprintln!("{}", lang.not_yours(&name));
        return Err(ExitCode::from(1));
    }
    if name == "root" {
        eprintln!("passwd: {}", if lang.de { "root hat kein eigenes Passwort; sudo fragt das von user (passwd user)" } else { "root has no password of its own; sudo asks user's (passwd user)" });
        return Err(ExitCode::from(1));
    }
    Ok(name)
}

/// The current password, counted in faillock's tally (refused unchecked while it holds).
fn current_right(lang: Lang, hash: &str) -> Result<(), ExitCode> {
    let say_locked = |left: i64| eprintln!("{}", lang.lock_lines(left));
    match faillock::locked_now(auth::ACCOUNT) {
        Ok(Some(left)) => {
            say_locked(left);
            return Err(fail(lang, None));
        }
        Ok(None) => {}
        Err(why) => return Err(fail(lang, Some(&format!("passwd: {why}")))),
    }
    let secret = match pass::from_tty(lang.current(), sudo::PASSWD_TIMEOUT_MS) {
        Ok(Got::Password(s)) => s,
        Ok(Got::NoTerminal) => return Err(fail(lang, Some(&format!("passwd: {}", lang.terminal_required())))),
        Ok(_) => return Err(fail(lang, Some(lang.none_given()))),
        Err(why) => return Err(fail(lang, Some(&format!("passwd: {why}")))),
    };
    match faillock::try_password(auth::ACCOUNT, hash, &secret) {
        Ok(Verdict::Right) => Ok(()),
        Ok(Verdict::Wrong) => {
            std::thread::sleep(std::time::Duration::from_millis(sudo::FAIL_DELAY_MS));
            Err(fail(lang, None))
        }
        Ok(Verdict::Locked(left)) => {
            say_locked(left);
            Err(fail(lang, None))
        }
        Err(why) => Err(fail(lang, Some(&format!("passwd: {why}")))),
    }
}

fn main() -> ExitCode {
    let lang = Lang::from_env(|k| std::env::var(k).ok());
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (ruid, euid, _) = sys::ids();
    if euid != 0 {
        eprintln!("passwd: {}", lang.effective_uid("/bin/passwd"));
        return ExitCode::from(1);
    }
    // As sudo: the caller's limits cannot make the tally's write fail between the check and its count.
    let _limits = match sys::unlimit() {
        Ok(l) => l,
        Err(why) => return fail(lang, Some(&format!("passwd: {why}"))),
    };
    if args.first().map(String::as_str) == Some("--first") {
        if ruid != 0 {
            eprintln!("passwd: --first: {}", if lang.de { "nur init fragt beim ersten Start" } else { "only init asks at the first start" });
            return ExitCode::from(1);
        }
        return first(lang);
    }
    let account = match account(lang, &args, ruid) {
        Ok(a) => a,
        Err(code) => return code,
    };
    if bitstree::of_pid(std::process::id()).inside() {
        return fail(lang, Some(&format!("passwd: {}", lang.tree_no_password())));
    }
    println!("{}", lang.changing(&account));
    // Only `user` (Georg, uid 1000) has the sudo password; any other account has none to change.
    if account != auth::ACCOUNT {
        return fail(lang, None);
    }
    let keep = auth::on_stick();
    let stored = match auth::stored(&keep) {
        Ok(s) => s,
        Err(why) => return fail(lang, Some(&format!("passwd: {why}"))),
    };
    if ruid != 0 {
        let Some(h) = stored else { return fail(lang, Some(&format!("passwd: {}", lang.no_password_set()))) };
        if let Err(code) = current_right(lang, &h) {
            return code;
        }
    }
    let tty = |p: &str| pass::from_tty(p, sudo::PASSWD_TIMEOUT_MS).map(Some);
    match new_twice(lang, &tty) {
        Ok(Some(secret)) => match auth::change(&keep, &secret, bitsinstall::hub::unix_now()) {
            Ok(()) => {
                println!("{}", lang.updated());
                ExitCode::SUCCESS
            }
            Err(why) => fail(lang, Some(&format!("passwd: {why}"))),
        },
        Ok(None) => fail(lang, Some(lang.none_given())),
        Err(Bad::Answer(why) | Bad::Input(why)) => fail(lang, Some(&why)),
    }
}

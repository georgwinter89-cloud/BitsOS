//! sudo's own rules without the system: the sudoers lines init writes, the account files, the 5-minute time
//! stamps per terminal session, faillock's three tries and its locked count, the command's environment and path,
//! the log lines, and the words as sudo's and passwd's (English and Arch's German).

use std::ffi::OsString;
use sudo::msg::Lang;
use sudo::users::{User, groups_of, parse_group, parse_passwd};
use sudo::{env, faillock, log, state, sudoers, ts};

const PASSWD: &str = "root:x:0:0:root:/root:/bin/sh\nuser:x:1000:1000:BitsOS programs:/data/home/1000:/bin/sh\nnobody:x:65534:65534:nobody:/:/bin/false\n";
const GROUP: &str = "root:x:0:\nwheel:x:998:user\nuser:x:1000:\nnobody:x:65534:\n";
const SUDOERS: &str = "## Arch's rules (sudoers(5))\nroot ALL=(ALL:ALL) ALL\n%wheel ALL=(ALL:ALL) ALL\n";

/// Arch's sudoers lines let root and the wheel group run everything as anyone, with the password; a user outside wheel is not in the sudoers file.
#[test]
fn arch_rules_let_wheel_and_root() {
    let users = parse_passwd(PASSWD);
    let groups = parse_group(GROUP);
    let rules = sudoers::parse(SUDOERS).unwrap();
    assert_eq!(rules.len(), 2);
    let user = users.iter().find(|u| u.uid == 1000).unwrap();
    assert_eq!(groups_of(user, &groups), vec![1000, 998]);
    let m = sudoers::matching(&rules, user, &groups);
    assert_eq!(m.len(), 1);
    assert_eq!((m[0].runas.as_str(), m[0].nopasswd), ("ALL : ALL", false));
    let root = users.iter().find(|u| u.uid == 0).unwrap();
    assert_eq!(sudoers::matching(&rules, root, &groups).len(), 1);
    let nobody = users.iter().find(|u| u.uid == 65534).unwrap();
    assert!(sudoers::matching(&rules, nobody, &groups).is_empty(), "not in the sudoers file");
    // Without the wheel line the user is not in it either.
    let no_wheel = parse_group("root:x:0:\nuser:x:1000:\n");
    assert!(sudoers::matching(&rules, user, &no_wheel).is_empty());
}

/// NOPASSWD parses; any other sudoers line is a parse error naming its line.
#[test]
fn other_lines_are_parse_errors() {
    assert_eq!(sudoers::parse("root ALL=(ALL:ALL) ALL\nuser ALL=(ALL) NOPASSWD: ALL\n").map(|r| r[1].nopasswd), Ok(true));
    for (bad, line) in [("root ALL=(ALL:ALL) /bin/ls\n", 1), ("\n\nDefaults env_reset\n", 3), ("% ALL=(ALL) ALL", 1), ("root host=(ALL) ALL", 1), ("root ALL=(bob) ALL", 1), ("root", 1)] {
        assert_eq!(sudoers::parse(bad), Err(line), "{bad:?}");
    }
}

/// A time stamp holds five minutes for its own terminal session only (not from the future), and sudo -k ends only that session's.
#[test]
fn time_stamps_last_five_minutes_per_session() {
    let k = ts::key(Some(("/dev/console", 7, 123)), (1, 1));
    assert_eq!(k, "tty=/dev/console sid=7 start=123");
    assert_eq!(ts::key(None, (42, 99)), "ppid=42 start=99");
    let t = ts::updated("", &k, 1000);
    assert!(ts::valid(&t, &k, 1000) && ts::valid(&t, &k, 1299));
    assert!(!ts::valid(&t, &k, 1300), "5 minutes and no more");
    assert!(!ts::valid(&t, &k, 999), "a record from the future counts for nothing");
    let other = ts::key(Some(("/dev/console", 8, 500)), (1, 1));
    assert!(!ts::valid(&t, &other, 1100), "a new session on the same terminal asks again");
    let both = ts::updated(&t, &other, 1100);
    assert!(ts::valid(&both, &k, 1100) && ts::valid(&both, &other, 1100));
    let one = ts::removed(&both, &k, 1100);
    assert!(!ts::valid(&one, &k, 1100) && ts::valid(&one, &other, 1100), "sudo -k ends only this session's");
    assert_eq!(ts::removed(&both, "x", 1500), "", "records that ran out go");
    // timestamp_update: a check that passed on a running record starts the 5 minutes again (sudo -v).
    let t = ts::updated("", &k, 100);
    assert!(ts::valid(&t, &k, 200));
    let again = ts::updated(&t, &k, 200);
    assert!(ts::valid(&again, &k, 450) && !ts::valid(&t, &k, 450), "updated at 200, still valid at 450");
    assert_eq!(ts::key(Some(("/dev/pts/a b", 1, 2)), (0, 0)), "tty=/dev/pts/a_b sid=1 start=2");
    let stat = "41 (a) b) S 1 41 41 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 5521 0 0";
    assert_eq!(ts::start_time(stat), Some(5521));
}

/// pam_faillock's tally: three failures within 15 minutes lock for 10 minutes after the last; older failures do not count.
#[test]
fn three_failures_lock_ten_minutes() {
    // The tally as try_password keeps it: one line added per failure.
    let mut t = String::new();
    for now in [100, 110] {
        t.push_str(&format!("{now}\n"));
        assert_eq!(faillock::locked(&t, now), None);
    }
    t.push_str("120\n");
    assert_eq!(faillock::locked(&t, 120), Some(600));
    assert_eq!(faillock::locked(&t, 719), Some(1));
    assert_eq!(faillock::locked(&t, 720), None, "unlocked after 10 minutes");
    t.push_str("1020\n1021\n");
    assert_eq!(faillock::locked(&t, 1021), None, "failures older than 15 minutes do not count");
    t.push_str("1022\n");
    assert_eq!(faillock::locked(&t, 1022), Some(600), "three new ones lock again beside the old lines");
    assert_eq!(faillock::locked("0\n500\n950\n", 950), None, "three failures, but not within 15 minutes");
}

/// sudo's and passwd's lines are sudo's own in English and Arch's translations in German, chosen by LC_ALL, LC_MESSAGES, LANG.
#[test]
fn words_as_sudo_says_them() {
    let en = Lang::from_env(|k| (k == "LANG").then(|| String::from("C.UTF-8")));
    let de = Lang::from_env(|k| (k == "LANG").then(|| String::from("de_DE.UTF-8")));
    let all = Lang::from_env(|k| match k {
        "LC_ALL" => Some(String::from("en_US.UTF-8")),
        "LANG" => Some(String::from("de_DE.UTF-8")),
        _ => None,
    });
    assert!(!en.de && de.de && !all.de, "LC_ALL comes before LANG");
    assert_eq!(en.prompt("user"), "[sudo] password for user: ");
    assert_eq!(de.prompt("user"), "[sudo] Passwort für user: ");
    assert_eq!(en.sorry(), "Sorry, try again.");
    assert_eq!(en.attempts(3), "3 incorrect password attempts");
    assert_eq!(en.attempts(1), "1 incorrect password attempt");
    assert_eq!(de.attempts(3), "3 Fehlversuche bei der Passwort-Eingabe");
    assert_eq!(en.not_in_sudoers("nobody"), "nobody is not in the sudoers file.");
    assert_eq!(de.not_in_sudoers("nobody"), "»nobody« ist nicht in der sudoers-Datei.\n");
    assert_eq!(en.lock_lines(600), "The account is locked due to 3 failed logins.\n(10 minutes left to unlock)");
    assert_eq!(de.lock_lines(541), "Das Konto ist wegen 3 fehlgeschlagener Anmelde-Versuche gesperrt.\n(noch 10 Minuten zum Entsperren)");
    assert_eq!(en.lock_lines(1), "The account is locked due to 3 failed logins.\n(1 minute left to unlock)");
    assert!(en.lecture().contains("#3) With great power comes great responsibility.") && en.lecture().ends_with("will not be visible.\n\n"));
    assert!(de.lecture().contains("#2) Denken Sie nach, bevor Sie tippen."));
    // passwd as Arch's (shadow with PAM).
    assert_eq!(en.updated(), "passwd: password updated successfully");
    assert_eq!(de.updated(), "passwd: Passwort erfolgreich geändert");
    assert_eq!((en.unchanged(), de.unchanged()), ("passwd: password unchanged", "passwd: Passwort nicht geändert"));
    assert_eq!(en.token_error(), "Authentication token manipulation error");
    assert_eq!(en.no_such_user("x"), "passwd: user 'x' does not exist");
    assert_eq!(en.not_yours("root"), "passwd: You may not view or modify password information for root.");
}

/// The journal lines are sudoers' formats: notice <85> for a command run, alert <81> for wrong passwords and users not in sudoers.
#[test]
fn log_lines_as_sudoers_writes_them() {
    let l = log::line(log::NOTICE, "user", None, "tty1", "/", "root", "/bin/id -u");
    assert_eq!(l, "<85>sudo: user : TTY=tty1 ; PWD=/ ; USER=root ; COMMAND=/bin/id -u\n");
    let w = log::line(log::ALERT, "user", Some(&log::attempts(3)), "pts/0", "/data", "root", "/bin/true");
    assert_eq!(w, "<81>sudo: user : 3 incorrect password attempts ; TTY=pts/0 ; PWD=/data ; USER=root ; COMMAND=/bin/true\n");
    assert_eq!(log::attempts(1), "1 incorrect password attempt");
    assert!(log::line(log::ALERT, "nobody", Some(log::NOT_IN_SUDOERS), "unknown", "/", "root", "list").contains(": user NOT in sudoers ; TTY=unknown"));
}

fn who(name: &str, uid: u32, shell: &str) -> User {
    User { name: name.into(), uid, gid: uid, home: format!("/home/{name}"), shell: shell.into() }
}

/// The command gets env_reset's environment: env_keep kept, env_check values without '/' or '%' kept, TZ only when safe, the target's HOME and SUDO_*.
#[test]
fn the_commands_environment_as_env_reset_gives_it() {
    let vars = [
        ("TERM", "linux"),
        ("LANG", "de_DE.UTF-8"),
        ("LC_TIME", "/etc/evil"),
        ("LANGUAGE", "de%n"),
        ("COLORTERM", "truecolor"),
        ("KRB5CCNAME", "FILE:/tmp/k"),
        ("TZ", "Europe/Berlin"),
        ("LD_PRELOAD", "/tmp/x.so"),
        ("PATH", "/bin"),
        ("HOME", "/data/home/1000"),
    ]
    .map(|(k, v)| (OsString::from(k), OsString::from(v)));
    let e = env::environment(vars.into_iter(), &who("user", 1000, "/bin/sh"), &who("root", 0, "/bin/bash"), "/bin/id");
    let get = |k: &str| e.iter().find(|(x, _)| x == k).map(|(_, v)| v.to_string_lossy().into_owned());
    for (k, v) in [("TERM", "linux"), ("LANG", "de_DE.UTF-8"), ("COLORTERM", "truecolor"), ("KRB5CCNAME", "FILE:/tmp/k"), ("TZ", "Europe/Berlin"), ("PATH", "/bin")] {
        assert_eq!(get(k).as_deref(), Some(v), "{k} is kept");
    }
    for k in ["LC_TIME", "LANGUAGE", "LD_PRELOAD"] {
        assert_eq!(get(k), None, "{k} is dropped (a '/' or '%' in a checked value, or not on a list)");
    }
    assert_eq!(get("HOME").as_deref(), Some("/home/root"));
    assert_eq!((get("SUDO_USER").as_deref(), get("SUDO_UID").as_deref(), get("SUDO_COMMAND").as_deref()), (Some("user"), Some("1000"), Some("/bin/id")));
    for (tz, safe) in [("Europe/Berlin", true), (":Europe/Berlin", true), ("/usr/share/zoneinfo/UTC", true), ("/etc/localtime", false), ("/usr/share/zoneinfoX/a", false), ("../../etc/shadow", false), ("Europe/../x", false), ("a b", false), ("UTC", true)] {
        assert_eq!(env::tz_is_safe(tz), safe, "{tz}");
    }
}

/// The command is looked up in PATH without '' and '.' (ignore_dot); a name with a '/' is taken as it is.
#[test]
fn the_path_skips_the_current_folder() {
    let exe = |p: &std::path::Path| p == std::path::Path::new("/bin/ls") || p == std::path::Path::new("ls") || p == std::path::Path::new("./ls");
    let ls = OsString::from("ls");
    assert_eq!(env::find_in_path(&ls, Some(&OsString::from(":.:/bin")), exe), Some("/bin/ls".into()), "ignore_dot: '' and '.' are skipped");
    assert_eq!(env::find_in_path(&ls, Some(&OsString::from(".:")), exe), None);
    assert_eq!(env::find_in_path(&OsString::from("./ls"), None, exe), Some("./ls".into()), "a name with a '/' as it is");
    // -s without SHELL: the invoking user's shell.
    let u = who("user", 1000, "/bin/sh");
    assert_eq!(env::shell_for_s(None, &u), OsString::from("/bin/sh"));
    assert_eq!(env::shell_for_s(Some("".into()), &u), OsString::from("/bin/sh"));
    assert_eq!(env::shell_for_s(Some("/bin/bash".into()), &u), OsString::from("/bin/bash"));
    assert_eq!(env::shell_text(&[OsString::from("echo"), OsString::from("a b;c")]), "echo a\\ b\\;c");
}

/// Parallel runs on one tally: each reads, adds its line and writes back under the file's lock; none is lost.
#[test]
fn the_state_file_counts_parallel_runs_one_after_another() {
    let dir = std::env::temp_dir().join(format!("sudo-state-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let d = dir.to_string_lossy().into_owned();
    let runs: Vec<_> = (0..16)
        .map(|i| {
            let d = d.clone();
            std::thread::spawn(move || {
                let mut h = state::Held::open(&d, "user").unwrap();
                let t = h.read().unwrap();
                std::thread::sleep(std::time::Duration::from_millis(5));
                h.write(&format!("{t}{i}\n")).unwrap();
            })
        })
        .collect();
    for r in runs {
        r.join().unwrap();
    }
    let mut h = state::Held::open(&d, "user").unwrap();
    assert_eq!(h.read().unwrap().lines().count(), 16, "every run's line is there");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(dir.join("user")).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    drop(h);
    std::fs::remove_dir_all(&dir).unwrap();
}

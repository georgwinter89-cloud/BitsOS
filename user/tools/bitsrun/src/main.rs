//! The `bitsrun` command (PK-3): `bitsrun [--store DIR] [--version V] [--plan] NAME [ARGS...]` starts an installed
//! program in its view (`--exec PROG`: another program of its tree in that view, such as a second .desktop file's
//! Exec); `bitsrun --root TREE [--name N] [--data DIR | --data-fd N] [--plan] -- CMD [ARGS...]` starts CMD in the
//! view of a bare root tree (tests); `bitsrun [--plan] --windows FILE [ARGS...]` starts a Windows program or
//! installer through Wine (wave 53).
#![forbid(unsafe_code)]

use bitspkg::names::{check_name, check_version};
use bitspkg::repo::trigger::DATA_FD;
use bitspkg::perm::Permission;
use bitspkg::store::Store;
use bitsrun::facts::{self, FsTree};
use bitsrun::plan::{self, Data, Input, Kind, Tree};
use bitsrun::{bwrap, event};
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, exit};

const USAGE: &str = "usage: bitsrun [--store DIR] [--version V] [--exec PROG] [--plan] NAME [ARGS...]
       bitsrun --root TREE [--name N] [--data DIR | --data-fd FD] [--no-net] [--plan] -- CMD [ARGS...]
       bitsrun [--plan] --windows FILE [ARGS...]
  NAME      an installed program (/apps/NAME/current, or --version V); --store DIR: the store root (default /)
  --exec    (with NAME) start PROG instead of the package's program: absolute in the view, or a name in /usr/bin
  --root    a program root tree (TREE/usr, TREE/etc); CMD absolute in the view, or a name in /usr/bin
  --data-fd (with --root and --name) the data folder as an open descriptor the caller handed over, a folder of
            the caller's uid; the program finds it as /proc/self/fd/3, never by a path (bitspkg's triggers, RV-6)
  --no-net  (with --root) a network namespace of its own and none of the system's fonts: the tree alone
            (bitspkg's triggers, PK-6d)
  --windows FILE (an absolute path, .exe or .msi) through the wine launcher, in the desktop
  --plan    print the view (binds in order, environment, notes) and start nothing";

#[derive(Default)]
struct Opts {
    store: Option<PathBuf>,
    version: Option<String>,
    root: Option<PathBuf>,
    name: Option<String>,
    data: Option<PathBuf>,
    data_fd: Option<i32>,
    /// `--exec`: the program of NAME's tree to start instead of the manifest's (the desktop's .desktop entries).
    exec: Option<String>,
    no_net: bool,
    plan: bool,
    /// `--windows`: `rest` is a Windows file and its arguments (wave 53).
    windows: bool,
    /// NAME or CMD, then the program's arguments as given (a file name need not be UTF-8).
    rest: Vec<OsString>,
}

/// A word bitsrun itself reads (an option's value, NAME, CMD) must be UTF-8; the program's arguments need not.
fn utf8(a: OsString, what: &str) -> Result<String, String> {
    a.into_string().map_err(|a| format!("{what} {:?} ist kein UTF-8", a.to_string_lossy()))
}

fn parse(args: Vec<OsString>) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut val = |what: &str| utf8(it.next().ok_or_else(|| format!("{what} braucht einen Wert"))?, what);
        match a.to_str().unwrap_or("") {
            "--store" => o.store = Some(val("--store")?.into()),
            "--version" => o.version = Some(val("--version")?),
            "--root" => o.root = Some(val("--root")?.into()),
            "--name" => o.name = Some(val("--name")?),
            "--data" => o.data = Some(val("--data")?.into()),
            "--data-fd" => o.data_fd = Some(val("--data-fd")?.parse().ok().filter(|n: &i32| *n >= 0).ok_or("--data-fd braucht eine Zahl ab 0")?),
            "--exec" => o.exec = Some(val("--exec")?),
            "--plan" => o.plan = true,
            "--no-net" => o.no_net = true,
            "--windows" => {
                o.windows = true;
                o.rest = it.collect();
                break;
            }
            "--" => {
                o.rest = it.collect();
                break;
            }
            "-h" | "--help" => return Err(USAGE.into()),
            s if s.starts_with("--") => return Err(format!("unbekannte Option {s}\n{USAGE}")),
            _ => {
                o.rest = std::iter::once(a).chain(it).collect();
                break;
            }
        }
    }
    if o.rest.is_empty() {
        return Err(USAGE.into());
    }
    Ok(o)
}

fn abs(p: &Path) -> Result<String, String> {
    let c = p.canonicalize().map_err(|e| format!("{}: {e}", p.display()))?;
    c.into_os_string().into_string().map_err(|_| format!("{}: Pfad ist kein UTF-8", p.display()))
}

/// The data folder must belong to the caller (the program's uid): bitsrun never runs as root, so it cannot give
/// it away; a missing one is made (0700) as install makes it.
fn data_folder(d: &Path, uid: u32) -> Result<String, String> {
    if !d.exists() {
        bitspkg::fsx::mkdir(d, 0o700)?;
        event("pkg.run.data.created", &[("path", &d.to_string_lossy())]);
    }
    let m = std::fs::symlink_metadata(d).map_err(|e| format!("{}: {e}", d.display()))?;
    if !m.is_dir() {
        return Err(format!("{}: der Datenordner ist kein Ordner", d.display()));
    }
    if m.uid() != uid {
        return Err(format!(
            "{}: der Datenordner gehört uid {}, das Programm läuft als uid {uid}; als root: chown {uid}:{uid} {}",
            d.display(),
            m.uid(),
            d.display()
        ));
    }
    abs(d)
}

/// The data folder handed over open (`--data-fd N`, RV-6): a folder of the caller's uid, checked on the
/// descriptor itself. It moves to bitspkg's DATA_FD, which bwrap and the program inherit (dup2 leaves it without
/// close-on-exec); the program reaches it as /proc/self/fd/<DATA_FD>. N then becomes /dev/null.
fn handed(fd: i32, uid: u32) -> Result<Data, String> {
    const F_GETFD: usize = 1;
    const F_SETFD: usize = 2;
    let (n, to) = (fd as usize, DATA_FD as usize);
    let why = |e: usys::Errno| format!("--data-fd {fd}: {e}");
    let st = usys::fstat(n).map_err(why)?;
    if st.file_type() != "directory" {
        return Err(format!("--data-fd {fd}: der Datenordner ist kein Ordner ({})", st.file_type()));
    }
    if st.uid != uid {
        return Err(format!("--data-fd {fd}: der Datenordner gehört uid {}, das Programm läuft als uid {uid}", st.uid));
    }
    if n == to {
        usys::fcntl(to, F_SETFD, 0).map_err(why)?;
        return Ok(Data::Fd(DATA_FD));
    }
    if usys::fcntl(to, F_GETFD, 0).is_ok() {
        return Err(format!("--data-fd {fd}: Deskriptor {DATA_FD} ist schon belegt"));
    }
    usys::dup2(n, to).map_err(why)?;
    let null = usys::open("/dev/null", usys::beneath::O_RDONLY | usys::beneath::O_CLOEXEC, 0).map_err(why)?;
    usys::dup2(null, n).map_err(why)?;
    usys::close(null).map_err(why)?;
    Ok(Data::Fd(DATA_FD))
}

struct Target {
    tree_dir: String,
    name: Option<String>,
    version: Option<String>,
    data: Option<Data>,
    perms: Vec<Permission>,
    program: String,
    args: Vec<OsString>,
    id: Option<u64>,
    /// `X-BitsOS-Window` of the installed version's `.desktop` entries.
    window: Option<String>,
}

fn installed(o: &Opts, uid: u32) -> Result<Target, String> {
    let st = Store::new(o.store.as_deref().unwrap_or(Path::new("/")));
    let name = &utf8(o.rest[0].clone(), "Programmname")?;
    check_name(name).map_err(|e| format!("Programmname: {e}"))?;
    let v = match &o.version {
        Some(v) => {
            if v.contains(':') {
                // pacman's epoch ("1:2.3-1") is no folder name; the store's folder for it is PK-6d's mapping.
                return Err(format!(
                    "Version {v}: eine Epoche (\"1:\") ist kein Ordnername; --version nimmt den Ordnernamen unter {}/",
                    st.pkg(name).display()
                ));
            }
            check_version(v).map_err(|e| format!("Version: {e}"))?;
            v.clone()
        }
        // This line reaches the desktop's card (PE-1), so no path: the event line names the package (CR-PE1-8).
        None => st.current(name).ok_or_else(|| format!("{name} ist nicht installiert"))?,
    };
    let vd = st.version_dir(name, &v);
    if !vd.is_dir() {
        return Err(format!("{name} {v} ist nicht installiert"));
    }
    let m = st.manifest(name, &v)?;
    // D8: the per-program root tree; a PK-4 view-layout package (usr/ at the top) is its own tree.
    let root_tree = vd.join("root").is_dir();
    let tree = if root_tree { vd.join("root") } else { vd.clone() };
    let program = match &o.exec {
        Some(e) => exec_in_view(e)?,
        None => {
            let prog = m.program.clone().ok_or_else(|| format!("{name} {v}: das Paket nennt kein Programm (program = ...)"))?;
            plan::program_in_view(&prog, root_tree)?
        }
    };
    Ok(Target {
        tree_dir: abs(&tree)?,
        name: Some(name.clone()),
        version: Some(v),
        data: Some(Data::Dir(data_folder(&st.data_dir(name), uid)?)),
        perms: m.permissions.clone(),
        program,
        args: o.rest[1..].to_vec(),
        // The id only names the program in the start's events (no kernel call takes it yet): one that cannot
        // be read is said there, and the start goes on without it as before. Once a kernel call decides rights by
        // it, an unreadable id must stop the start instead.
        id: st.program_id(name).unwrap_or_else(|e| {
            event("pkg.run.id_unreadable", &[("name", name), ("reason", &e)]);
            None
        }),
        window: facts::window(&m.launch.iter().map(|l| vd.join(&l.desktop)).collect::<Vec<_>>()),
    })
}

/// `--exec PROG` as a path in the view: an absolute one as given, a bare name in /usr/bin; the same rule as the
/// manifest's program (inside usr/, opt/ or srv/ of the tree, no `..`).
fn exec_in_view(e: &str) -> Result<String, String> {
    let rel = match e.strip_prefix('/') {
        Some(r) => r.to_string(),
        None if !e.contains('/') => format!("usr/bin/{e}"),
        None => return Err(format!("--exec {e:?}: ein absoluter Pfad in der Sicht oder ein Name in /usr/bin")),
    };
    plan::program_in_view(&rel, false).map_err(|err| format!("--exec: {err}"))
}

fn bare(o: &Opts, root: &Path, uid: u32) -> Result<Target, String> {
    if let Some(n) = &o.name {
        check_name(n).map_err(|e| format!("--name: {e}"))?;
    }
    let cmd = &utf8(o.rest[0].clone(), "Befehl")?;
    let program = if cmd.starts_with('/') { cmd.clone() } else { format!("/usr/bin/{cmd}") };
    plan::program_in_view(program.trim_start_matches('/'), false)?;
    Ok(Target {
        tree_dir: abs(root)?,
        name: o.name.clone(),
        version: None,
        data: match (&o.name, &o.data, o.data_fd) {
            (_, Some(_), Some(_)) => return Err("--data und --data-fd schließen sich aus".into()),
            (Some(_), Some(d), None) => Some(Data::Dir(data_folder(d, uid)?)),
            (Some(_), None, Some(fd)) => Some(handed(fd, uid)?),
            (None, Some(_), _) => return Err("--data braucht --name".into()),
            (None, None, Some(_)) => return Err("--data-fd braucht --name".into()),
            (_, None, None) => None,
        },
        perms: Vec::new(),
        program,
        args: o.rest[1..].to_vec(),
        id: None,
        window: None,
    })
}

fn run(o: Opts) -> Result<(), String> {
    let uid = usys::getuid().map_err(|e| format!("getuid: {e}"))? as u32;
    if usys::geteuid().expect("geteuid cannot fail") == 0 {
        return Err("bitsrun startet keine Programme als root: als Benutzer (uid 1000) aufrufen".into());
    }
    if o.windows {
        return windows(&o);
    }
    let t = match &o.root {
        Some(_) if o.exec.is_some() => return Err("--exec gilt nur für ein installiertes Programm (NAME), nicht mit --root".into()),
        None if o.data_fd.is_some() => return Err("--data-fd gehört zu --root".into()),
        Some(r) => bare(&o, r, uid)?,
        None => installed(&o, uid)?,
    };
    let (home, user) = facts::person(uid);
    let tree = FsTree(PathBuf::from(&t.tree_dir));
    // Only names and values bitsrun can read are looked at; ENV_PASS's are plain words, others never pass.
    let (env, skipped) = facts::environment();
    // BR-9: a browser from the repositories starts as the stick's launcher starts Brave (before the facts: the
    // downloads folder it may make is one of them).
    let browser = match (&o.root, &t.data) {
        (None, Some(Data::Dir(d))) => {
            let stick = Store::new(o.store.as_deref().unwrap_or(Path::new("/"))).data_dir(bitsrun::browser::BRAVE.stick_data);
            bitsrun::browser_run::prepare(&tree, &t.program, Path::new(d), &stick, &home, uid, o.plan)?
        }
        _ => None,
    };
    let mut system = facts::system(Path::new("/etc"), uid, &home);
    let no_fonts = system.fonts.is_none() && !o.no_net;
    if o.no_net {
        // A trigger's output is hashed in the manifest and shared in the store: it comes from the tree alone, so
        // its view has neither the network nor the system's fonts.
        system.fonts = None;
    }
    let input = Input {
        tree: &tree,
        tree_dir: t.tree_dir.clone(),
        name: t.name.clone(),
        data: t.data.clone(),
        home: home.clone(),
        user,
        system,
        permissions: &t.perms,
        env,
        program: t.program.clone(),
        args: t.args.clone(),
        window: t.window.clone(),
    };
    let mut p = plan::build(&input)?;
    if let Some(b) = browser {
        b.apply(&mut p);
    }
    if o.no_net {
        if o.root.is_none() {
            return Err("--no-net gehört zu --root".into());
        }
        p.ops.insert(0, plan::Op::UnshareNet);
    }
    if no_fonts {
        p.notes.push(format!("Schriften: das System hat keinen Ordner {}; das Programm sieht nur die Schriften seines Baums", plan::SYSTEM_FONTS));
    }
    if !skipped.is_empty() {
        p.notes.push(format!("Umgebung: Einträge ohne UTF-8 weggelassen: {}", skipped.join(", ")));
    }
    // ProgramId (PACKAGES.md 8, PM-3): the kernel gives it at execve to a process that executes a file of a package
    // version in the root view's /apps (crates/proc program_id.rs), so the program bwrap starts carries it; a
    // tree outside /apps (`--root`, another `--store`) gets none. bitsrun reports it.
    let id = t.id.map(|i| i.to_string()).unwrap_or_else(|| "-".into());
    if o.plan {
        println!("tree {}", t.tree_dir);
        println!("program_id {id} (der Kern gibt sie beim Start einer Datei aus /apps)");
        for op in &p.ops {
            println!("{op}");
        }
        for (k, v) in &p.env {
            println!("env {k}={v}");
        }
        println!("chdir {}", p.chdir);
        println!("run {}", p.argv.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" "));
        for n in &p.notes {
            println!("note {n}");
        }
        return Ok(());
    }
    if tree.kind("usr/lib/ld-linux-x86-64.so.2") == Kind::Missing {
        event("pkg.run.no_loader", &[("tree", &t.tree_dir)]);
    }
    let name = t.name.clone().unwrap_or_default();
    let ver = t.version.clone().unwrap_or_default();
    event("pkg.run.program_id", &[("name", &name), ("id", &id), ("set", "by the kernel at execve when the program lies in /apps")]);
    for n in &p.notes {
        event("pkg.run.note", &[("name", &name), ("note", n)]);
    }
    event(
        "pkg.run.start",
        &[("name", &name), ("version", &ver), ("program", &t.program), ("ops", &p.ops.len().to_string()), ("via", bwrap::BWRAP)],
    );
    let e = Command::new(bwrap::BWRAP).args(bwrap::args(&p)).env_clear().envs(p.env.iter().cloned()).exec();
    Err(format!("{} lässt sich nicht starten: {e}", bwrap::BWRAP))
}

/// `--windows FILE [ARGS]`: the launcher replaces bitsrun (same pid: the desktop's start keeps it, the program's
/// window opens in the room it was started from).
fn windows(o: &Opts) -> Result<(), String> {
    if o.store.is_some() || o.version.is_some() || o.root.is_some() || o.exec.is_some() || o.no_net {
        return Err("--windows nimmt nur --plan dazu".into());
    }
    let file = utf8(o.rest[0].clone(), "Datei")?;
    let argv = bitsrun::windows::command(&file, &o.rest[1..])?;
    match std::fs::metadata(&file) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Err(format!("{file} ist keine Datei")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(format!("{file} gibt es nicht")),
        Err(e) => return Err(format!("{file} lässt sich nicht lesen: {e}")),
    }
    if o.plan {
        println!("run {}", argv.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" "));
        return Ok(());
    }
    event("pkg.run.windows", &[("file", &file), ("via", bitsrun::windows::WINE)]);
    let e = Command::new(&argv[0]).args(&argv[1..]).exec();
    Err(format!("{} lässt sich nicht starten: {e}", bitsrun::windows::WINE))
}

fn main() {
    let o = match parse(std::env::args_os().skip(1).collect()) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            exit(2);
        }
    };
    if let Err(e) = run(o) {
        event("pkg.run.refused", &[("reason", &e)]);
        // The person at the screen reads this line on the desktop's card (PE-1: "» " marks it); the event line
        // above is the desk's.
        eprintln!("» {e}");
        exit(1);
    }
}

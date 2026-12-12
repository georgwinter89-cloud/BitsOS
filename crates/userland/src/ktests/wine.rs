//! WN-1: `\BITSOS2\wine\` (CachyOS's Wine, the WoW64 build) and its launcher `\BITSOS2\bin\wine`. Both tests are
//! class Program: Wine is a program tree, tested on real hardware only (CONTRACTS section 4, Georg 30.10.).
//! - `ul.pkg.wine`: every file's size, the SHA-256 of those up to 1 MiB, the licences, the parts the stage leaves out
//!   are absent, the libraries as V2's loader resolves them for the two programs and every Unix library (each file of
//!   lib/ is loaded by one of them), `wine --check` as uid 1000 and 0, and the environment the launcher gives Wine
//!   (`wine --env`); W63: the parts (wine-mono, wine-gecko, DXVK, vkd3d-proton, Carlito, Caladea) and their licences.
//! - `ul.wine.console`: Wine's own console programs through the launcher as root (handed to uid 1000) in the
//!   machine's Windows folder /data/windows: its first start (when the folder is not ready yet) makes it (uid
//!   1000's, C: = drive_c); `cmd /c ver` 64-bit and 32-bit (WoW64), the registry, a file written on C: is the Linux
//!   file (removed again), Wine waits through /dev/ntsync (V2's ntsync counters rise), the drive letters are the
//!   map's (c: only; Wine's z: and a stale letter are gone after the next start), and Wine met no syscall, ioctl or
//!   socket option V2 does not answer beyond the named ones (`/proc/bitsos/syscalls`); W63: the folder holds DXVK's
//!   and vkd3d-proton's DLLs (the tree's, 64-bit in system32, 32-bit in syswow64), Gecko's links into the tree and
//!   Mono's registration.

use super::office::sh;
use super::pkg::{Line, TEST_STICK_ID, list, program_tree, tree_file_ok, tree_list};
use super::{SEC, finish, read, start_as, text, wait_for};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use ktest::{TestResult, kassert, ktest};

const TREE: &str = "/boot/BITSOS2/wine/";
const LIBS: &str = "/boot/BITSOS2/wine/lib/";
const UNIX: &str = "/boot/BITSOS2/wine/lib/wine/x86_64-unix/";
const LAUNCHER: &str = "/boot/BITSOS2/bin/wine";
const LDSO: &str = "/usr/lib/ld-linux-x86-64.so.2";
const PFX: &str = "/data/windows";
/// The launcher's mark of a finished first start (wineboot, the registry on disk, the drive letters).
const READY: &str = "/data/windows/.bitsos-ready";
/// Files up to this size are hashed (a test cost, not a limit).
const HASH_UP_TO: u64 = 1 << 20;
/// What the stage leaves out (user/ports/wine-launcher/scripts/stage-v2.sh, its list `LEFT_OUT`).
const LEFT_OUT: &[&str] = &[
    "winex11.so", "winex11.drv", "winepulse.so", "winegstreamer.so", "winedmo.so", "kerberos.so", "gphoto2.so", "sane.so",
    "wineusb.so", "winscard.so", "wpcap.so", "opencl.so",
];
/// What V2 does not answer and Wine meets, each accepted with its reason (the keys of `unanswered`); anything else
/// Wine meets is a gap to fix in its crate.
const ACCEPTED: &[(&str, &str)] = &[
    ("enosys rseq", "glibc registers rseq at each thread start and runs on without it"),
    ("enosys userfaultfd", "Wine's write watches fall back to mprotect"),
    ("ioctl 0x82307201", "VFAT_IOCTL_READDIR_BOTH: Linux's ext4 answers ENOTTY too (vfat only)"),
    ("ioctl 0x802c542a", "TCGETS2 on the test's pipes: Linux answers ENOTTY too"),
    ("ioctl 0x5401", "TCGETS on the test's pipes: Linux answers ENOTTY too"),
    ("ioctl 0x5413", "TIOCGWINSZ on Wine's output redirected to a file or pipe: Linux answers ENOTTY too (V2's ttys answer it)"),
];
/// DXVK's and vkd3d-proton's folders in the tree, their DLLs and their 64-bit and 32-bit subfolders (DXVK's release
/// names the 32-bit one x32, vkd3d-proton's x86). The DLL lists follow the launcher's DXVK_DLLS and VKD3D_DLLS
/// (user/ports/wine-launcher/bitsos/wine), their source, as does the WINEDLLOVERRIDES `env_ok` expects.
const D3D_PARTS: &[(&str, &[&str], [&str; 2])] = &[
    ("dxvk", &["d3d8", "d3d9", "d3d10core", "d3d11", "dxgi"], ["x64", "x32"]),
    ("vkd3d-proton", &["d3d12", "d3d12core"], ["x64", "x86"]),
];
/// The longest wait for one start of Wine: a stuck one, not a slow one (the first start copies Wine's programs to C:).
const WINE_SECS: u64 = 900;

fn wine_pkg() -> TestResult {
    let l = list()?;
    let own = tree_list(TREE)?;
    let (tree, launcher) = program_tree(&l, &own, TREE, "wine")?;
    let has = |rel: &str| tree.iter().any(|e| e.path.strip_prefix(TREE) == Some(rel));
    for rel in ["VERSION.txt", "LICENSES/README.txt", "bin/wine", "bin/wineserver", "lib/wine/x86_64-unix/ntdll.so",
        "lib/wine/x86_64-unix/winewayland.so", "lib/wine/x86_64-windows/notepad.exe", "share/wine/wine.inf", "etc/fonts/fonts.conf"] {
        kassert!(has(rel), "{TREE}{rel} is not in the image's list (stage again with scripts/stage-v2.sh)");
    }
    kassert!(tree.iter().any(|e| e.path.starts_with(&format!("{TREE}LICENSES/wine/"))), "no licence text of Wine");
    let under = |dir: &str| tree.iter().any(|e| e.path.strip_prefix(TREE).is_some_and(|r| r.starts_with(dir)));
    for dir in ["share/wine/mono/wine-mono-", "share/wine/gecko/wine-gecko-", "fonts/Carlito-", "fonts/Caladea-"] {
        kassert!(under(dir), "no {TREE}{dir}... in the image's list (stage again: scripts/stage-parts.sh)");
    }
    for (dir, files, arches) in D3D_PARTS {
        for arch in arches {
            for d in *files {
                kassert!(has(&format!("{dir}/{arch}/{d}.dll")), "{TREE}{dir}/{arch}/{d}.dll is not in the image's list");
            }
        }
    }
    for p in ["wine-mono", "wine-gecko", "ttf-carlito", "ttf-caladea", "dxvk", "vkd3d-proton"] {
        kassert!(under(&format!("LICENSES/{p}/")), "no licence text of {p}");
    }
    for e in &tree {
        let name = e.path.rsplit('/').next().unwrap_or(e.path);
        kassert!(!LEFT_OUT.contains(&name) && !name.ends_with(".a"), "{} is in the tree; the stage leaves it out", e.path);
    }
    let id = read("/boot/BITSOS2/STICK.ID").trim().to_ascii_lowercase();
    let t0 = time::now_ns();
    for e in &tree {
        if let Err(err) = tree_file_ok(e, e.size <= HASH_UP_TO) {
            return Err(if id == TEST_STICK_ID { err } else { format!("{err} (copy \\BITSOS2\\wine\\ to this stick again)") });
        }
    }
    let read_ms = (time::now_ns() - t0) / 1_000_000;
    let found = loader(&tree)?;
    for uid in [1000u32, 0] {
        let s = start_as("/bin/sh", &["sh", &launcher, "--check"], None, false, Some(uid))?;
        let code = finish(&s, 120 * SEC)?;
        let out = text(&s.out);
        let has = |p: &str| out.lines().any(|x| x.starts_with(p));
        kassert!(code == 0, "wine --check as uid {uid}: exit {code}\n{}", s.both());
        kassert!(has("wine: tree /boot/BITSOS2/wine: ok") && out.contains(" found, none missing"), "uid {uid}:\n{out}");
        kassert!(has("wine: desktop: ") && has("wine: windows folder: /data/windows (data volume") && has("wine: ntsync: /dev/ntsync"), "uid {uid}:\n{out}");
        let user = if uid == 0 { "wine: user: runs as uid 1000 (started by root: chpst -u 1000:1000)" } else { "wine: user: runs as uid 1000" };
        kassert!(out.lines().any(|x| x == user), "uid {uid}, want '{user}':\n{out}");
    }
    env_ok(&launcher)?;
    klog::event!(Info, "ul", "pkg.wine", files = tree.len(), read_ms = read_ms, libraries = found);
    Ok(())
}
ktest!("ul.pkg.wine", Program, wine_pkg);

/// The loader as Wine runs: bin/ with LD_LIBRARY_PATH=lib, each Unix library with its own folder (ntdll.so is loaded
/// before them); every file of lib/ is loaded by one of them. The count of libraries found.
fn loader(tree: &[Line]) -> Result<usize, String> {
    let mut cmd = format!("exec 2>&1; for f in {TREE}bin/wine {TREE}bin/wineserver");
    for e in tree.iter().filter(|e| e.path.starts_with(UNIX) && e.path.ends_with(".so")) {
        cmd.push(' ');
        cmd.push_str(e.path);
    }
    cmd.push_str(&format!("; do {LDSO} --library-path {LIBS}:{UNIX} --list $f || echo LDSO-FAILED $f; done | sed -n 's/^[[:space:]]*//; s/ (0x[0-9a-f]*)$//; /=>/p; /LDSO-FAILED/p' | sort -u"));
    let out = sh(&cmd, Some(1000), 300)?;
    let bad: Vec<&str> = out.lines().filter(|x| x.contains("not found") || x.starts_with("LDSO-FAILED")).collect();
    kassert!(bad.is_empty(), "the loader misses libraries: {bad:?}");
    let found: Vec<&str> = out.lines().filter_map(|x| x.split_once(" => ").map(|(_, p)| p)).collect();
    for p in &found {
        kassert!(p.starts_with("/usr/lib/") || p.starts_with(TREE), "a library from {p}, neither /usr/lib nor {TREE}");
    }
    for e in tree.iter().filter(|e| e.path.starts_with(LIBS) && !e.path[LIBS.len()..].contains('/')) {
        kassert!(found.contains(&e.path), "{} is in {LIBS} but nothing loads it from there", e.path);
    }
    Ok(found.len())
}

/// What `wine --env` gives Wine.
fn env_ok(launcher: &str) -> TestResult {
    let out = sh(&format!("exec sh {launcher} --env"), Some(1000), 60)?;
    let get = |k: &str| out.lines().find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('=')));
    for (k, want) in [
        ("WINEPREFIX", PFX),
        ("HOME", "/data/home/1000"),
        ("LD_LIBRARY_PATH", "/boot/BITSOS2/wine/lib"),
        ("FONTCONFIG_FILE", "/boot/BITSOS2/wine/etc/fonts/fonts.conf"),
        ("WINEDLLOVERRIDES", "d3d8,d3d9,d3d10core,d3d11,dxgi,d3d12,d3d12core=n"),
        ("WINEDEBUG", "fixme-all"),
        ("DBUS_SESSION_BUS_ADDRESS", "disabled:"),
    ] {
        kassert!(get(k) == Some(want), "wine --env: {k}={:?}, want {want}\n{out}", get(k));
    }
    kassert!(get("DISPLAY").is_none(), "an X display leaks into Wine (it has no X11 driver)\n{out}");
    Ok(())
}

/// What `/proc/bitsos/syscalls` lists as not answered, with counts: `enosys <name>` for an unknown number, `ioctl
/// <cmd>` for ENOTTY, `sockopt <level> <optname>` for ENOPROTOOPT.
fn unanswered() -> Result<Vec<(String, u64)>, String> {
    let t = read("/proc/bitsos/syscalls");
    kassert!(t.contains("usercopy "), "/proc/bitsos/syscalls cannot be read: {t:?}");
    let num = |w: Option<&str>, key: &str| w.and_then(|w| w.strip_prefix(key)).and_then(|v| v.parse::<u64>().ok());
    let mut v = Vec::new();
    for l in t.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        match w.as_slice() {
            [_, name, calls, _, "ENOSYS"] => v.push((format!("enosys {name}"), num(Some(calls), "calls=").ok_or(format!("bad line {l:?}"))?)),
            ["gap", "ioctl", cmd, "ENOTTY", n] => v.push((format!("ioctl {}", cmd.trim_start_matches("cmd=")), num(Some(n), "count=").ok_or(format!("bad line {l:?}"))?)),
            ["gap", "sockopt", lv, opt, "ENOPROTOOPT", n] => v.push((format!("sockopt {lv} {opt}"), num(Some(n), "count=").ok_or(format!("bad line {l:?}"))?)),
            _ => {}
        }
    }
    Ok(v)
}

/// The keys of `after` whose count rose since `before` and that `ACCEPTED` does not name. Other programs on the machine
/// count into the same lines: a key here names what to look at, the program is in the boot's Info log.
fn new_gaps(before: &[(String, u64)], after: &[(String, u64)]) -> Vec<String> {
    let was = |k: &str| before.iter().find(|(b, _)| b == k).map_or(0, |(_, n)| *n);
    after.iter().filter(|(k, n)| *n > was(k) && !ACCEPTED.iter().any(|(a, _)| a == k)).map(|(k, n)| format!("{k} (+{})", n - was(k))).collect()
}

/// `wine --console ARGS` as root (the launcher hands over to uid 1000); its stdout, the exit code checked.
fn console(args: &str) -> Result<String, String> {
    let cmd = format!("exec sh {LAUNCHER} --console {args}");
    let s = start_as("/bin/sh", &["sh", "-c", &cmd], None, false, Some(0))?;
    let code = finish(&s, WINE_SECS * SEC)?;
    let (out, err) = (text(&s.out), text(&s.err));
    let n = said_errors(args, &format!("{out}\n{err}"));
    klog::event!(Info, "ul", "wine.console", args = args, code = code, err_lines = n);
    kassert!(code == 0, "{cmd}: exit {code}\n{}", s.both());
    Ok(out)
}

/// Wine's own error lines in `log` (its note of what it missed), each one once, for the scenario's list of gaps; how
/// many there were.
fn said_errors(what: &str, log: &str) -> usize {
    let errs: Vec<&str> = log.lines().filter_map(|l| l.split_once(":err:").map(|(_, r)| r)).collect();
    let mut said: Vec<&str> = Vec::new();
    for e in &errs {
        if !said.contains(e) {
            said.push(e);
            klog::event!(Info, "ul", "wine.err", of = what, line = *e);
        }
    }
    errs.len()
}

/// The prefix's drive letters as `x: target` lines, sorted (the links named `x:` and `x::`).
fn letters() -> Result<String, String> {
    sh(&format!("cd {PFX}/dosdevices && for e in [a-z]: [a-z]::; do [ -L \"$e\" ] && echo \"$e $(readlink \"$e\")\"; done; exit 0"), Some(0), 30)
}

fn wine_console() -> TestResult {
    let ns = vfs::root_ns();
    let state = || read("/run/bitsos/data-state");
    // The data volume comes after the boot (made at the first one): waited for while the kernel says it is coming.
    let settled = wait_for(900 * SEC, || !matches!(state().split_whitespace().next(), Some("waiting" | "creating") | None));
    kassert!(settled && state().starts_with("mounted ") && state().contains(" rw"), "no writable data volume: /run/bitsos/data-state says {:?}", state());
    // The machine's own Windows folder: its first start is tested when it is not ready yet (a new machine, or one
    // whose first start was cut off), every later step on every run.
    let first = ns.lookup(READY).is_err();
    let out = sh(&format!("exec sh {LAUNCHER} --check"), Some(0), 120)?;
    let folder = if first { "wine: windows folder: /data/windows (data volume; made at the first start;" } else { "wine: windows folder: /data/windows (data volume; C: = " };
    kassert!(out.contains(folder) && out.contains("wine: ntsync: /dev/ntsync"), "want '{folder}':\n{out}");
    let gaps0 = unanswered()?;
    let int80 = klog::metrics::value("syscall.int80.enosys");
    let (dev0, obj0) = (klog::metrics::value("ntsync.devices.opened"), klog::metrics::value("ntsync.objects.created"));
    let t0 = time::now_ns();
    let out = console("cmd /c ver")?;
    let first_ms = (time::now_ns() - t0) / 1_000_000;
    kassert!(out.contains("Microsoft Windows 10.0."), "cmd /c ver:\n{out}");
    kassert!(out.contains("is new: wineboot --init") == first, "the Windows folder was {} ready, yet:\n{out}", if first { "not" } else { "" });
    if first {
        // Root's start runs in uid 1000's run folder; wineboot's output is kept there.
        said_errors("wineboot --init", &read("/run/user/1000/wine/wineboot.log"));
        kassert!(ns.lookup(READY).is_ok(), "the first start left no {READY}");
    }
    // W53: the background preparation's Background class (BusyBox's chrt and ionice, as `wine --prepare` runs Wine),
    // taken by uid 1000.
    let class = sh("exec chrt -i 0 ionice -c 3 sh -c 'chrt -p $$; ionice -p $$'", Some(1000), 30)?;
    kassert!(class.contains("SCHED_IDLE") && class.contains("idle"), "chrt -i 0 ionice -c 3 as uid 1000:\n{class}");
    let (dev1, obj1) = (klog::metrics::value("ntsync.devices.opened"), klog::metrics::value("ntsync.objects.created"));
    kassert!(dev1 > dev0 && obj1 > obj0, "Wine did not use /dev/ntsync: devices opened {dev0} -> {dev1}, objects {obj0} -> {obj1}");
    let own = sh(&format!("stat -c '%u %a' {PFX} {PFX}/drive_c && ls {PFX}/system.reg {PFX}/drive_c/windows/system32/notepad.exe"), Some(0), 30)?;
    kassert!(own.starts_with("1000 700\n1000 "), "{PFX} and its drive_c: owner and mode {own}");
    kassert!(letters()? == "c: ../drive_c\nd: /data\n", "drive letters after the start: {:?}, want c: and d: (the drive map's)", letters());
    // D: in Wine is the data volume: cmd lists its folders, BitsOS's own appdata among them; Wine hides its own
    // folder (/data/windows) from every listing.
    let out = console("cmd /c 'dir /b D:\\'")?;
    let has = |n: &str| out.lines().any(|l| l.trim_end() == n);
    kassert!(has("home") && has("appdata") && !has("windows"), "cmd /c dir /b D:\\ (want /data's home and appdata, not windows):\n{out}");
    let out = console("C:\\\\windows\\\\syswow64\\\\cmd.exe /c ver")?;
    kassert!(out.contains("Microsoft Windows 10.0."), "32-bit cmd.exe (WoW64):\n{out}");
    let out = console("reg query 'HKCU\\Software\\Wine'")?;
    kassert!(out.contains("HKEY_CURRENT_USER\\Software\\Wine\\"), "reg query:\n{out}");
    console("cmd /c 'echo wn1>C:\\wn1-ktest.txt'")?;
    let c = read(&format!("{PFX}/drive_c/wn1-ktest.txt"));
    sh(&format!("rm -f {PFX}/drive_c/wn1-ktest.txt"), Some(1000), 30)?;
    kassert!(c.trim_end() == "wn1", "C:\\wn1-ktest.txt is {PFX}/drive_c/wn1-ktest.txt: {c:?}");
    // Wine's own z:, a stale d: and a device guess d::, as an older start may have left them: the next start writes
    // the map's letters only.
    sh(&format!("cd {PFX}/dosdevices && ln -s / z: && rm d: && ln -s /tmp d: && ln -s /dev/null d::"), Some(1000), 30)?;
    console("cmd /c ver")?;
    kassert!(letters()? == "c: ../drive_c\nd: /data\n", "drive letters after a start with z:, a stale d: and d:: there: {:?}", letters());
    kassert!(ns.lookup("/tmp/.wine-1000").is_ok(), "no wineserver folder /tmp/.wine-1000");
    parts_ok()?;
    // Wine's server ends 3 s after its last program; the test leaves nothing running.
    sh(&format!("WINEPREFIX={PFX} exec {TREE}bin/wineserver -w"), Some(1000), 60)?;
    let new = new_gaps(&gaps0, &unanswered()?);
    kassert!(new.is_empty(), "Wine met calls V2 does not answer (fix each in its crate, or name it in ACCEPTED with why): {new:?}");
    let int80_now = klog::metrics::value("syscall.int80.enosys");
    kassert!(int80_now == int80, "int 0x80 calls V2 does not answer: {int80} -> {int80_now} (the boot's Info log names them)");
    klog::event!(Info, "ul", "wine.console_done", first = first, first_start_ms = first_ms, ntsync_objects = obj1 - obj0);
    Ok(())
}
ktest!("ul.wine.console", Program, wine_console);

/// W63: the parts in the machine's Windows folder, as the preparation left them: DXVK's and vkd3d-proton's DLLs are
/// the tree's (64-bit in system32, 32-bit in syswow64), Gecko's C: folders link into the tree, Mono's runtime path
/// is set and its support package installed. Which ones Wine then loads and that they draw: host/tests/wn/05-stage.sh
/// (loaded as native) and host/tests/minipc/wine-parts.sh (devices, Gecko, .NET).
fn parts_ok() -> TestResult {
    let win = format!("{PFX}/drive_c/windows");
    let mut cmd = String::from("r=0");
    for (dir, files, [a64, a32]) in D3D_PARTS {
        for d in *files {
            cmd.push_str(&format!("; cmp -s {TREE}{dir}/{a64}/{d}.dll {win}/system32/{d}.dll || {{ echo system32/{d}.dll; r=1; }}"));
            cmd.push_str(&format!("; cmp -s {TREE}{dir}/{a32}/{d}.dll {win}/syswow64/{d}.dll || {{ echo syswow64/{d}.dll; r=1; }}"));
        }
    }
    cmd.push_str("; exit $r");
    let s = start_as("/bin/sh", &["sh", "-c", &cmd], None, false, Some(1000))?;
    let code = finish(&s, 60 * SEC)?;
    kassert!(code == 0, "DLLs in {win} that are not the tree's: {}", s.both());
    let links = sh(&format!("for d in system32 syswow64; do readlink {win}/$d/gecko/*/wine_gecko; done"), Some(1000), 30)?;
    let to: Vec<&str> = links.lines().collect();
    kassert!(to.len() == 2 && to[0].starts_with(&format!("{TREE}share/wine/gecko/wine-gecko-")) && to[0].ends_with("-x86_64")
        && to[1].ends_with("-x86"), "Gecko's C: folders are not the links into the tree: {links:?}");
    let out = console("reg query 'HKCU\\Software\\Wine\\Mono'")?;
    kassert!(out.contains(&format!("\\\\?\\unix{TREE}share/wine/mono/wine-mono-")), "Mono's RuntimePath:\n{out}");
    let reg = read(&format!("{PFX}/system.reg"));
    kassert!(reg.contains("\"DisplayName\"=\"Wine Mono Windows Support\""), "Wine Mono's support package is not installed in {PFX}");
    Ok(())
}

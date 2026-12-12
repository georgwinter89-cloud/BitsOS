//! W53 FS ktests of the lock table as programs see it: `fs.locks.proc` reads /proc/locks and fdinfo through the
//! real vfs path while held test processes lock (a waiting request shows under its blocker), and
//! `fs.locks.programs` runs `/bin/abi-fslocks` (user/abi-tests/c/fslocks.c) in its seven modes against CachyOS's
//! transcripts (`user/abi-tests/expected/fslocks-*.txt`). Safe and rerunnable: own processes and files, every
//! wait has a deadline (the hypervisor's, never judged as a time).

use crate::fcntl;
use crate::ktest_kit::{diff_known, have, Held as T};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicI64, Ordering};
use hal::entry::UserContext;
use ktest::{TestResult, kassert, ktest};
use uapi::ab::fcntl::*;
use uapi::nr;

const SEC: u64 = 1_000_000_000;
const O_RDWR: u64 = 2;
const O_CREAT: u64 = 0o100;
const AT_FDCWD: u64 = -100i64 as u64;

fn open_in(t: &mut T, path: &str) -> i64 {
    let mut b = Vec::from(path.as_bytes());
    b.push(0);
    t.put(0x600, &b);
    let a = t.a(0x600);
    t.call(nr::OPENAT, &[AT_FDCWD, a, O_RDWR | O_CREAT, 0o600])
}

fn flock_bytes(l_type: i16, start: i64, len: i64) -> [u8; FLOCK_SIZE] {
    let mut b = [0u8; FLOCK_SIZE];
    b[0..2].copy_from_slice(&l_type.to_le_bytes());
    b[8..16].copy_from_slice(&start.to_le_bytes());
    b[16..24].copy_from_slice(&len.to_le_bytes());
    b
}

fn setlk(t: &mut T, fd: i64, cmd: u64, l_type: i16, start: i64, len: i64) -> i64 {
    t.put(0x700, &flock_bytes(l_type, start, len));
    let a = t.a(0x700);
    let mut args = [0u64; 6];
    args[..3].copy_from_slice(&[fd as u64, cmd, a]);
    let mut c = crate::SysCtx { proc: &t.p, thread: &t.th, user: &mut t.ctx, args };
    fcntl::sys_fcntl(&mut c)
}

fn text(path: &str) -> Result<String, String> {
    let b = vfs::root_ns().read_file(path, 1 << 20).map_err(|e| format!("read {path}: {e:?}"))?;
    String::from_utf8(b).map_err(|_| format!("{path} is not UTF-8"))
}

/// The lines of /proc/locks about inode `ino` of the test file, without their leading number.
fn lines_of(ino: u64) -> Result<Vec<String>, String> {
    let key = format!(":{ino} ");
    Ok(text("/proc/locks")?.lines().filter(|l| l.contains(&key)).map(|l| String::from(l.split_once(": ").map_or(l, |(_, r)| r))).collect())
}

/// The lock lines for `pid` as /proc/locks prints them, the dev:ino column left out.
fn want(prefix: &str, typ: &str, pid: u32, range: &str) -> String {
    format!("{prefix}POSIX  ADVISORY  {typ} {pid} {range}")
}

fn masked(l: &str, ino: u64) -> String {
    l.split(' ').filter(|w| !w.ends_with(&format!(":{ino}"))).collect::<Vec<_>>().join(" ")
}

ktest!("fs.locks.proc", Safe, proc_locks);
/// /proc/locks and fdinfo while a holds a lock and b waits for it: a's line, b's request under it ("-> "), the
/// fdinfo "lock:" line of a's fd only; after a's unlock b holds the lock and nothing waits.
fn proc_locks() -> TestResult {
    let path = format!("/tmp/fs-locks-proc-{}", time::now_ns());
    let posix0 = proc::locks::posix_count();
    let r = (|| -> TestResult {
        let mut a = T::new("fs-locks-a")?;
        let mut b = T::new("fs-locks-b")?;
        let fa = open_in(&mut a, &path);
        let fb = open_in(&mut b, &path);
        kassert!(fa >= 0 && fb >= 0, "open {fa} {fb}");
        let ino = vfs::root_ns().lookup(&path).map_err(|e| format!("lookup: {e:?}"))?.inode.meta.ino;
        kassert!(setlk(&mut a, fa, F_SETLK, 1, 0, 10) == 0, "a F_SETLK W 0..9");
        let l: Vec<String> = lines_of(ino)?.iter().map(|l| masked(l, ino)).collect();
        kassert!(l == [want("", "WRITE", a.p.pid, "0 9")], "/proc/locks with a's lock: {l:?}");
        let fdinfo = text(&format!("/proc/{}/fdinfo/{fa}", a.p.pid))?;
        let locks: Vec<String> = fdinfo.lines().filter(|l| l.starts_with("lock:\t")).map(|l| masked(l, ino)).collect();
        kassert!(locks == [format!("lock:\t1: {}", want("", "WRITE", a.p.pid, "0 9"))], "a's fdinfo: {fdinfo:?}");
        let fdinfo_b = text(&format!("/proc/{}/fdinfo/{fb}", b.p.pid))?;
        kassert!(!fdinfo_b.contains("lock:"), "b's fdinfo shows a lock it does not hold: {fdinfo_b:?}");
        // b waits for 0..0 in a helper thread that plays b's thread.
        let (bp, bth) = (b.p.clone(), b.th.clone());
        let mem = b.a(0x780);
        let _ = b.p.mm.copy_to_user(mem, &flock_bytes(0, 0, 1));
        let res = Arc::new(AtomicI64::new(i64::MIN));
        let r2 = res.clone();
        let h = sched::spawn("fs-locks-wait", sched::Class::Normal, move || {
            let mut ctx = UserContext::new(0x40_0078, hal::USER_TOP - 4096);
            let mut c = crate::SysCtx { proc: &bp, thread: &bth, user: &mut ctx, args: [fb as u64, F_SETLKW, mem, 0, 0, 0] };
            r2.store(fcntl::sys_fcntl(&mut c), Ordering::Release);
        })
        .map_err(|e| format!("spawn: {e:?}"))?;
        let waiting = want("-> ", "READ", b.p.pid, "0 0");
        let until = time::now_ns() + 5 * SEC;
        let mut l = Vec::new();
        while time::now_ns() < until && res.load(Ordering::Acquire) == i64::MIN {
            l = lines_of(ino)?.iter().map(|l| masked(l, ino)).collect();
            if l.len() == 2 {
                break;
            }
            sched::sleep_ms(2);
        }
        kassert!(l == [want("", "WRITE", a.p.pid, "0 9"), waiting], "/proc/locks with b waiting: {l:?} (b: {})", res.load(Ordering::Acquire));
        kassert!(setlk(&mut a, fa, F_SETLK, 2, 0, 0) == 0, "a F_SETLK F_UNLCK");
        kassert!(h.join_timeout(5 * SEC), "b did not get the lock within 5 s of a's unlock");
        kassert!(res.load(Ordering::Acquire) == 0, "b's F_SETLKW: {}", res.load(Ordering::Acquire));
        let l: Vec<String> = lines_of(ino)?.iter().map(|l| masked(l, ino)).collect();
        kassert!(l == [want("", "READ", b.p.pid, "0 0")], "/proc/locks after a's unlock: {l:?}");
        Ok(())
    })();
    let gone = vfs::root_ns().remove(&path);
    r?;
    kassert!(gone.is_ok(), "remove {path}: {gone:?}");
    // The held processes ended: their locks went with them (`release_owner`).
    kassert!(proc::locks::posix_count() <= posix0, "POSIX locks left: {} (start {posix0})", proc::locks::posix_count());
    Ok(())
}

ktest!("fs.locks.programs", Safe, programs);
/// `abi-fslocks` in its seven modes, line by line against CachyOS.
fn programs() -> TestResult {
    if !have("/bin/abi-fslocks") {
        if have("/bin/abi-ids") {
            return Err(String::from("the image has ABI programs but not /bin/abi-fslocks (did it fail to build?)"));
        }
        return ktest::fail("the user/abi-tests programs are not in this image (no musl sysroot when it was built)");
    }
    let modes: [(&str, &str); 7] = [
        ("order", include_str!("../../../user/abi-tests/expected/fslocks-order.txt")),
        ("sqlite", include_str!("../../../user/abi-tests/expected/fslocks-sqlite.txt")),
        ("owners", include_str!("../../../user/abi-tests/expected/fslocks-owners.txt")),
        ("proc", include_str!("../../../user/abi-tests/expected/fslocks-proc.txt")),
        ("deadlock", include_str!("../../../user/abi-tests/expected/fslocks-deadlock.txt")),
        ("closed", include_str!("../../../user/abi-tests/expected/fslocks-closed.txt")),
        ("replace", include_str!("../../../user/abi-tests/expected/fslocks-replace.txt")),
    ];
    for (mode, expected) in modes {
        let out = proc::stdio::Capture::new(1 << 20);
        let argv = ["abi-fslocks", mode];
        let env = ["HOME=/", "PATH=/bin", "ABI_TEST=1"];
        let mut o = proc::SpawnOptions::new(&argv, &env, policy::ProgramId(1));
        o.stdin = Some(proc::stdio::Input::new(Vec::new()) as Arc<dyn vfs::File>);
        o.stdout = Some(out.clone() as Arc<dyn vfs::File>);
        o.stderr = Some(out.clone() as Arc<dyn vfs::File>);
        let p = proc::spawn_with("/bin/abi-fslocks", &o).map_err(|e| format!("spawn: {e}"))?;
        let Some(code) = p.wait(Some(120 * SEC)) else {
            p.kill(9);
            let ended = p.wait(Some(10 * SEC));
            return Err(format!("abi-fslocks {mode} did not end within 120 s (after a kill: {ended:?}):\n{}", String::from_utf8_lossy(&out.contents())));
        };
        let got = String::from_utf8_lossy(&out.contents()).into_owned();
        let d = diff_known(&got, expected, &|_, _| false);
        kassert!(code == 0 && d.is_empty(), "abi-fslocks {mode} differs from CachyOS (exit {code}):\n{}", d.join("\n"));
        klog::event!(Info, "ktest", "fslocks.program", mode = mode, lines = got.lines().count());
    }
    Ok(())
}

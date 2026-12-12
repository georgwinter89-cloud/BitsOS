//! STB ktest `fs.setid.exec`: set-uid and set-gid program files at execve as Linux 7.3.1 (`bprm_fill_uid`,
//! `cap_bprm_creds_from_file`), with the real rights: a uid 1000 shell (busybox) runs copies of /bin/fs-setid that
//! the kernel made root's. The set-uid copy runs with euid, saved and fs uid 0 and the real uid 1000, AT_SECURE 1
//! and dumpable 0; a set-gid copy with group x gives its group; set-gid without group x, a nosuid mount,
//! no_new_privs, a user namespace and a set-uid script give nothing; a set-uid interpreter gives its owner.
//! `mnt_may_suid`: a mount of another mount namespace (reached by an fd) and a file system made in a user namespace
//! the caller is not in give nothing. `secureexec`: the parent-death signal is cleared, RLIMIT_STACK is clamped for
//! the layout, and euid 0 running a set-uid-1000 file is still a secure exec. A /proc/<pid>/mem opened before the
//! target's set-uid exec reads and writes nothing of the new image.
//! Safe and rerunnable: fresh mounts under /tmp, unmounted at the end.

use crate::fs13_ktests::ScratchMount;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};
use ktest::{TestResult, kassert, ktest};
use vfs::mount_ns::MNT_NOSUID;

const SEC: u64 = 1_000_000_000;
const PROG: &str = "/bin/fs-setid";
static RUN: AtomicU64 = AtomicU64::new(0);

const PLAIN: &str = "uid=1000,1000,1000,1000 gid=1000,1000,1000,1000 secure=0 dumpable=1";
const SETUID: &str = "uid=1000,0,0,0 gid=1000,1000,1000,1000 secure=1 dumpable=0";
const SETGID: &str = "uid=1000,1000,1000,1000 gid=1000,5,5,5 secure=1 dumpable=0";

/// `name` in `dir`: `data` with `perm`, owned by uid 0 and group `gid`.
fn put(dir: &str, name: &str, data: &[u8], perm: u32, gid: u32) -> Result<String, String> {
    put_as(dir, name, data, perm, 0, gid)
}

fn put_as(dir: &str, name: &str, data: &[u8], perm: u32, uid: u32, gid: u32) -> Result<String, String> {
    let path = format!("{dir}/{name}");
    let d = vfs::root_ns().create_file_bytes(path.as_bytes(), perm, data).map_err(|e| format!("create {path}: {e}"))?;
    d.inode.meta.set_owner(uid, gid);
    d.inode.meta.set_perm(perm);
    Ok(path)
}

/// `sh -c <cmd>` as uid 1000; its one line of output.
fn run(cmd: &str) -> Result<String, String> {
    run_as(cmd, 1000)
}

/// `sh -c <cmd>` as `uid` (root sets up the namespace cases and drops to 1000 itself).
fn run_as(cmd: &str, uid: u32) -> Result<String, String> {
    let out = proc::stdio::Capture::new(1 << 12);
    let err = proc::stdio::Capture::new(1 << 12);
    let argv = ["sh", "-c", cmd];
    let env = ["HOME=/", "PATH=/bin"];
    let mut o = proc::SpawnOptions::new(&argv, &env, policy::ProgramId(1));
    o.uid = uid;
    o.stdout = Some(out.clone() as Arc<dyn vfs::node::File>);
    o.stderr = Some(err.clone() as Arc<dyn vfs::node::File>);
    let p = proc::spawn_with("/bin/sh", &o).map_err(|e| format!("spawn: {e}"))?;
    if p.wait(Some(30 * SEC)).is_none() {
        p.kill(9);
        p.wait(Some(5 * SEC));
        return Err(format!("{cmd}: still ran after 30 s"));
    }
    let text = String::from_utf8_lossy(&out.contents()).trim_end().into();
    kassert!(matches!(p.status(), Some(proc::ExitStatus::Exited(0))), "{cmd}: {:?}, said {text:?} / {:?}", p.status(), String::from_utf8_lossy(&err.contents()));
    Ok(text)
}

fn setid_exec() -> TestResult {
    if vfs::root_ns().lookup(PROG).is_err() {
        return ktest::fail("/bin/fs-setid is not in this image (xtask builds host/tests/fs/progs into every image)");
    }
    let data = vfs::root_ns().read_file(PROG, 16 << 20).map_err(|e| format!("read {PROG}: {e}"))?;
    let n = RUN.fetch_add(1, Ordering::Relaxed);
    let (dir, nodir) = (format!("/tmp/setid-{n}"), format!("/tmp/setid-{n}-nosuid"));
    let _m = ScratchMount::new(dir.clone(), 0o755, Some(1024), None)?;
    let _n = ScratchMount::new(nodir.clone(), 0o755, Some(1024), Some(MNT_NOSUID))?;
    let plain = put(&dir, "plain", &data, 0o755, 0)?;
    let suid = put(&dir, "suid", &data, 0o4755, 0)?;
    let sgid = put(&dir, "sgid", &data, 0o2755, 5)?;
    let sgid_nx = put(&dir, "sgid-nx", &data, 0o2745, 5)?;
    let on_nosuid = put(&nodir, "suid", &data, 0o4755, 0)?;
    let script = put(&dir, "script", format!("#!{plain}\n").as_bytes(), 0o4755, 0)?;
    let via_suid = put(&dir, "via-suid", format!("#!{suid}\n").as_bytes(), 0o755, 0)?;
    for (what, cmd, want) in [
        ("a plain copy", plain.clone(), PLAIN),
        ("set-uid root", suid.clone(), SETUID),
        ("set-gid with group x", sgid, SETGID),
        ("set-gid without group x", sgid_nx, PLAIN),
        ("set-uid on a nosuid mount", on_nosuid, PLAIN),
        ("set-uid under no_new_privs", format!("setpriv --nnp {suid}"), PLAIN),
        ("a set-uid script", script, PLAIN),
        ("a script with a set-uid interpreter", via_suid, SETUID),
    ] {
        let got = run(&cmd)?;
        kassert!(got == want, "{what}: {got:?}, Linux gives {want:?}");
    }
    // A user namespace without a map: root (the owner) has no name there, so the file gives nothing.
    let got = run(&format!("unshare -U {suid}"))?;
    kassert!(got.starts_with("uid=65534,65534,65534,65534 ") && got.ends_with("secure=0 dumpable=1"), "in a user namespace: {got:?}");
    beyond_the_bits(&dir, &plain, &suid, &data)
}

/// What `mnt_may_suid` and `secureexec` decide beyond the file's own bits.
fn beyond_the_bits(dir: &str, plain: &str, suid: &str, data: &[u8]) -> TestResult {
    // `check_mnt`: the scratch mount kept open by fd, then a new mount namespace: the mount is a foreign one.
    let got = run_as(&format!("{PROG} foreign {dir}"), 0)?;
    kassert!(got == PLAIN, "set-uid on another mount namespace's mount: {got:?}, Linux gives {PLAIN:?}");
    // `current_in_userns(sb->s_user_ns)`: a tmpfs mounted in a child user namespace, entered from the initial one.
    let uns = format!("{dir}/uns");
    vfs::root_ns().mkdir_p_bytes(uns.as_bytes(), 0o755).map_err(|e| format!("mkdir {uns}: {e}"))?;
    let got = run_as(&format!("{PROG} userns {plain} {uns}"), 0)?;
    kassert!(got == PLAIN, "set-uid on a file system of a user namespace the caller is not in: {got:?}, Linux gives {PLAIN:?}");
    // `id_changed`: euid 0 with real uid 1000 runs a set-uid-1000 file; the ids become the real ones, the exec
    // stays a secure one (AT_SECURE 1), and dumpable follows the ids (1).
    let to_user = put_as(dir, "suid-1000", data, 0o4755, 1000, 1000)?;
    let got = run_as(&format!("{PROG} euid0 {to_user}"), 0)?;
    let want = "uid=1000,1000,1000,1000 gid=1000,1000,1000,1000 secure=1 dumpable=1";
    kassert!(got == want, "euid 0 runs a set-uid-1000 file: {got:?}, Linux gives {want:?}");
    // `begin_new_exec`: the parent-death signal survives a plain exec and is cleared by a secure one.
    for (what, prog, want) in [("a plain copy", plain, "pdeath=10"), ("set-uid root", suid, "pdeath=0")] {
        let got = run(&format!("{PROG} pdeath {prog}"))?;
        kassert!(got == want, "PR_SET_PDEATHSIG across {what}: {got:?}, Linux gives {want:?}");
    }
    // RLIMIT_STACK unlimited moves a plain program's mmap area low; a secure exec lays out with 8 MiB.
    for (what, prog, want) in [("a plain copy", plain, "map=low"), ("set-uid root", suid, "map=high")] {
        let got = run(&format!("ulimit -s unlimited && {prog} show-map"))?;
        kassert!(got == want, "ulimit -s unlimited, {what}: {got:?}, Linux gives {want:?}");
    }
    // /proc/<pid>/mem opened before the target's set-uid exec: nothing of the new image is read or written.
    let got = run(&format!("{PROG} mem {suid}"))?;
    let untouched = ["read=0/0 ", "read=-1/5 "].iter().any(|r| got.contains(r)) && ["write=0/0 ", "write=-1/5 "].iter().any(|w| got.contains(w));
    kassert!(untouched && got.ends_with("buf=SECRET"), "a mem handle from before the set-uid exec: {got:?}, Linux reads and writes nothing (0)");
    // maps, environ and auxv opened then show nothing of the set-uid image either: maps and environ nothing at all (Linux:
    // `mmget_not_zero` on the dead old mm), auxv never the new image's AT_SECURE (Linux reads the old saved auxv, V2
    // nothing: procfs `BoundFile`).
    kassert!(got.contains("shown maps=0 environ=0 auxv=") && got.contains(" secure=0\n"), "maps/environ/auxv handles from before the set-uid exec: {got:?}");
    Ok(())
}
// proves: set-id files give their owner at execve as Linux, not on nosuid or foreign mounts, not to old handles
ktest!("fs.setid.exec", Safe, setid_exec);

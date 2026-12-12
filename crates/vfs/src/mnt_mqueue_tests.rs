//! mqueue's mounts and directory (ipc/mqueue.c) through mount(2) and the path calls, with `mnt_tests`' fake caller.

use super::*;

/// mqueue as Linux's ipc/mqueue.c: one instance per IPC namespace (a second mount shows the same queues), a
/// directory that takes queues only (mkdir, symlink, mknod of a device and link are EPERM), and `mq_queues_max`
/// (256) queues for a creator that is not root, ENOSPC past it; root may go past it (CAP_SYS_RESOURCE).
#[test]
fn an_mqueue_instance_is_its_ipc_namespaces() {
    let (ns, _) = view();
    let mem = Mem::new();
    let fds = FdTable::new();
    let fs = FsState::new();
    let s = Sys { mem: &mem, fds: &fds, fs: &fs, ns: &ns, cred: Cred::ROOT, subject: policy::Subject::KERNEL };
    let p = Fake { admin: true, pivots: Cell::new(0), sb_admin: Cell::new(false), ipc: Default::default() };
    let st = |x: &[u8]| mem.cstr(x);
    let root = Ctx::kernel(&ns);
    root.mkdir(None, b"/b/x", 0o755).unwrap();
    root.mkdir(None, b"/b/y", 0o755).unwrap();
    assert_eq!(sys_mount::mount(&s, [st(b"mqueue"), st(b"/b/x"), st(b"mqueue"), 0, 0, 0], &p), 0);
    assert_eq!(sys_mount::mount(&s, [st(b"mqueue"), st(b"/b/y"), st(b"mqueue"), 0, 0, 0], &p), 0);
    let (x, y) = (root.lookup(None, b"/b/x", true).unwrap(), root.lookup(None, b"/b/y", true).unwrap());
    assert!(Arc::ptr_eq(&x.mnt.sb, &y.mnt.sb), "two mounts in one IPC namespace show one instance");
    let user = Ctx { cred: USER, ..Ctx::kernel(&ns) };
    for i in 0..crate::mount_fs::MQ_QUEUES_MAX {
        let at = if i % 2 == 0 { "x" } else { "y" };
        user.open(None, alloc::format!("/b/{at}/q{i}").as_bytes(), O_CREAT | O_WRONLY, 0o644).unwrap();
    }
    assert_eq!(errno(user.open(None, b"/b/x/more", O_CREAT | O_WRONLY, 0o644)), ENOSPC, "the 257th queue of the namespace");
    assert_eq!(errno(user.open(None, b"/b/y/more", O_CREAT | O_WRONLY, 0o644)), ENOSPC, "through the other mount too");
    root.open(None, b"/b/x/root-may", O_CREAT | O_WRONLY, 0o644).unwrap();
    for (what, r) in [
        ("mkdir", root.mkdir(None, b"/b/x/d", 0o755).map(|_| ())),
        ("symlink", root.symlink(b"q0", None, b"/b/x/l").map(|_| ())),
        ("mknod of a device", root.mknod(None, b"/b/x/n", uapi::S_IFCHR | 0o600, 0x0103).map(|_| ())),
        ("link", root.link(None, b"/b/x/q0", None, b"/b/x/q0-again", false)),
    ] {
        assert_eq!(r.err(), Some(EPERM), "{what} in an mqueue directory");
    }
    user.unlink(None, b"/b/x/q0").unwrap();
    user.unlink(None, b"/b/x/root-may").unwrap();
    user.open(None, b"/b/y/more", O_CREAT | O_WRONLY, 0o644).unwrap();
}

/* abi-fslocks: POSIX record locks, OFD locks and flock as several processes see them (W53 FS; CachyOS is the
 * oracle). Modes (argv[1]):
 *   order   Linux's list order (an owner's locks together, a new owner's at the end: F_GETLK reports the first
 *           conflicting lock in that order), merges and splits seen from another process, F_OFD_GETLK with
 *           F_UNLCK (the caller's own overlapping lock)
 *   sqlite  sqlite's locking protocol between processes (SHARED, RESERVED, PENDING, EXCLUSIVE, the downgrade)
 *   owners  threads share the POSIX owner, fork does not inherit POSIX locks but shares OFD and flock locks,
 *           flock beside fcntl, any close of the file drops the POSIX locks (also of a second open), exit and
 *           exec (close-on-exec) release them, an unlinked file and a hard link, F_SETLKW ended by a signal,
 *           F_GETLK's pid in a child pid namespace
 *   proc    /proc/locks (waiting requests nested under their blockers, handed to the lock a waiter got) and the
 *           fdinfo "lock:" lines of POSIX, OFD and flock locks
 *   deadlock  EDEADLK for circles of two, three and twelve owners, none beyond the walk's bound (thirteen), none
 *           through a request behind an OFD lock, none for an OFD request
 *   closed  a close of the fd while a thread of the process waits in F_SETLKW: EBADF and no lock left
 *   replace /proc/locks order after in-place replaces, a merge, cuts and an unlock
 * Every process of a run is pinned to CPU 0: Linux lists /proc/locks per CPU, newest first within one, which is
 * V2's order for all. Pids are printed as roles (parent, child1, ...), the test file's dev:ino as "F"; other
 * files' lines of /proc/locks are left out. Waits for a blocked child look at /proc/locks, never at a clock. */
#define _GNU_SOURCE
#include "fslocks.h"

/* ---- order ---------------------------------------------------------------------------------------------- */

static void mode_order(void) {
    int fd = make_file("order");
    if (write(fd, "0123456789", 10) != 10)
        printf("write failed\n");
    int up[2], down[2];
    if (pipe(up) || pipe(down))
        return;
    showlk("parent: F_SETLK F_RDLCK 10..19", fd, F_SETLK, F_RDLCK, 10, 10);
    flush_all();
    pid_t c1 = fork();
    if (c1 == 0) {
        int f = open(path, O_RDWR);
        showlk("child1: F_SETLK F_RDLCK 0..9", f, F_SETLK, F_RDLCK, 0, 10);
        tell(up[1]);
        hear(down[0]);
        _exit(0);
    }
    roles[1] = c1;
    hear(up[0]);
    showlk("parent: F_SETLK F_RDLCK 30..39", fd, F_SETLK, F_RDLCK, 30, 10);
    flush_all();
    pid_t c2 = fork();
    if (c2 == 0) {
        int f = open(path, O_RDWR);
        showlk("child2: F_GETLK F_WRLCK 0..19 (the parent's group is older)", f, F_GETLK, F_WRLCK, 0, 20);
        showlk("child2: F_GETLK F_WRLCK 0..9", f, F_GETLK, F_WRLCK, 0, 10);
        showlk("child2: F_GETLK F_WRLCK 25..", f, F_GETLK, F_WRLCK, 25, 0);
        _exit(0);
    }
    roles[2] = c2;
    reap(c2);
    showlk("parent: F_SETLK F_UNLCK all", fd, F_SETLK, F_UNLCK, 0, 0);
    showlk("parent: F_SETLK F_RDLCK 0..4 (behind child1's now)", fd, F_SETLK, F_RDLCK, 0, 5);
    showlk("parent: F_GETLK F_WRLCK 0.. (child1's; never its own)", fd, F_GETLK, F_WRLCK, 0, 0);
    flush_all();
    c2 = fork();
    if (c2 == 0) {
        int f = open(path, O_RDWR);
        showlk("child2: F_GETLK F_WRLCK 0..", f, F_GETLK, F_WRLCK, 0, 0);
        _exit(0);
    }
    roles[2] = c2;
    reap(c2);
    tell(down[1]);
    reap(c1);
    /* Merges and splits, seen from a child. */
    showlk("parent: F_SETLK F_UNLCK all", fd, F_SETLK, F_UNLCK, 0, 0);
    showlk("parent: F_SETLK F_WRLCK 0..9", fd, F_SETLK, F_WRLCK, 0, 10);
    showlk("parent: F_SETLK F_WRLCK 10..19 (merges)", fd, F_SETLK, F_WRLCK, 10, 10);
    showlk("parent: F_SETLK F_RDLCK 5..5 (splits)", fd, F_SETLK, F_RDLCK, 5, 1);
    showlk("parent: F_SETLK F_WRLCK 30..39", fd, F_SETLK, F_WRLCK, 30, 10);
    showlk("parent: F_SETLK F_WRLCK 20..29 (joins both)", fd, F_SETLK, F_WRLCK, 20, 10);
    flush_all();
    c2 = fork();
    if (c2 == 0) {
        int f = open(path, O_RDWR);
        showlk("child2: F_GETLK F_RDLCK 0..", f, F_GETLK, F_RDLCK, 0, 0);
        showlk("child2: F_GETLK F_WRLCK 5..", f, F_GETLK, F_WRLCK, 5, 0);
        showlk("child2: F_GETLK F_RDLCK 5..", f, F_GETLK, F_RDLCK, 5, 0);
        showlk("child2: F_GETLK F_RDLCK 40..", f, F_GETLK, F_RDLCK, 40, 0);
        _exit(0);
    }
    roles[2] = c2;
    reap(c2);
    showlk("parent: F_SETLK F_UNLCK all", fd, F_SETLK, F_UNLCK, 0, 0);
    /* F_OFD_GETLK with F_UNLCK finds the caller's own lock. */
    int o1 = open(path, O_RDWR), o2 = open(path, O_RDWR);
    showlk("F_OFD_SETLK F_RDLCK 5..15 on o1", o1, F_OFD_SETLK, F_RDLCK, 5, 11);
    showlk("F_OFD_GETLK F_UNLCK 0..9 on o1 (its own lock)", o1, F_OFD_GETLK, F_UNLCK, 0, 10);
    showlk("F_OFD_GETLK F_UNLCK 16..20 on o1", o1, F_OFD_GETLK, F_UNLCK, 16, 5);
    showlk("F_OFD_GETLK F_UNLCK 0..9 on o2", o2, F_OFD_GETLK, F_UNLCK, 0, 10);
    showlk("F_OFD_GETLK F_WRLCK 0..9 on o2", o2, F_OFD_GETLK, F_WRLCK, 0, 10);
    showlk("F_GETLK F_UNLCK on o1", o1, F_GETLK, F_UNLCK, 0, 10);
    close(o1);
    close(o2);
    close(fd);
    unlink(path);
}

/* ---- sqlite --------------------------------------------------------------------------------------------- */

#define PENDING 0x40000000l
#define RESERVED (PENDING + 1)
#define SHARED_FIRST (PENDING + 2)
#define SHARED_SIZE 510l

/* sqlite's unixLock to SHARED: a read lock on PENDING, the shared range, PENDING released. */
static void sql_shared(const char *who, int fd) {
    char l[96];
    snprintf(l, sizeof l, "%s: SHARED: F_RDLCK PENDING", who);
    showlk(l, fd, F_SETLK, F_RDLCK, PENDING, 1);
    snprintf(l, sizeof l, "%s: SHARED: F_RDLCK shared range", who);
    showlk(l, fd, F_SETLK, F_RDLCK, SHARED_FIRST, SHARED_SIZE);
    snprintf(l, sizeof l, "%s: SHARED: F_UNLCK PENDING", who);
    showlk(l, fd, F_SETLK, F_UNLCK, PENDING, 1);
}

static void mode_sqlite(void) {
    int fd = make_file("sqlite");
    int up1[2], down1[2], up2[2], down2[2];
    if (pipe(up1) || pipe(down1) || pipe(up2) || pipe(down2))
        return;
    flush_all();
    pid_t r1 = fork();
    if (r1 == 0) {
        int f = open(path, O_RDWR);
        sql_shared("reader1", f);
        tell(up1[1]);
        hear(down1[0]);
        showlk("reader1: unlock: F_UNLCK shared range", f, F_SETLK, F_UNLCK, SHARED_FIRST, SHARED_SIZE);
        tell(up1[1]);
        hear(down1[0]);
        _exit(0);
    }
    roles[1] = r1;
    hear(up1[0]);
    sql_shared("writer", fd);
    showlk("writer: RESERVED: F_WRLCK RESERVED", fd, F_SETLK, F_WRLCK, RESERVED, 1);
    flush_all();
    pid_t w2 = fork();
    if (w2 == 0) {
        int f = open(path, O_RDWR);
        char out[LINE];
        showlk("writer2: RESERVED (busy)", f, F_SETLK, F_WRLCK, RESERVED, 1);
        showlk("writer2: F_GETLK F_WRLCK RESERVED", f, F_GETLK, F_WRLCK, RESERVED, 1);
        tell(up2[1]);
        /* Waits for the writer's RESERVED. */
        fmtlk(out, "writer2: RESERVED with F_SETLKW (waited)", f, F_SETLKW, F_WRLCK, RESERVED, 1);
        send_line(up2[1], out);
        hear(down2[0]);
        _exit(0);
    }
    roles[2] = w2;
    hear(up2[0]);
    wait_waiters(1);
    showlk("writer: PENDING: F_WRLCK PENDING", fd, F_SETLK, F_WRLCK, PENDING, 1);
    flush_all();
    pid_t r2 = fork();
    if (r2 == 0) {
        int f = open(path, O_RDWR);
        showlk("reader2: SHARED: F_RDLCK PENDING (refused: a writer is pending)", f, F_SETLK, F_RDLCK, PENDING, 1);
        showlk("reader2: F_GETLK F_RDLCK PENDING", f, F_GETLK, F_RDLCK, PENDING, 1);
        _exit(0);
    }
    roles[3] = r2;
    reap(r2);
    showlk("writer: EXCLUSIVE: F_WRLCK shared range (reader1 holds SHARED)", fd, F_SETLK, F_WRLCK, SHARED_FIRST, SHARED_SIZE);
    showlk("writer: F_GETLK F_WRLCK shared range", fd, F_GETLK, F_WRLCK, SHARED_FIRST, SHARED_SIZE);
    tell(down1[1]);
    hear(up1[0]);
    showlk("writer: EXCLUSIVE after reader1 let go", fd, F_SETLK, F_WRLCK, SHARED_FIRST, SHARED_SIZE);
    flush_all();
    r2 = fork();
    if (r2 == 0) {
        int f = open(path, O_RDWR);
        showlk("reader2: F_GETLK F_RDLCK shared range", f, F_GETLK, F_RDLCK, SHARED_FIRST, SHARED_SIZE);
        _exit(0);
    }
    roles[3] = r2;
    reap(r2);
    /* The downgrade to SHARED: the range becomes a read lock, PENDING and RESERVED go together. */
    showlk("writer: downgrade: F_RDLCK shared range", fd, F_SETLK, F_RDLCK, SHARED_FIRST, SHARED_SIZE);
    showlk("writer: downgrade: F_UNLCK PENDING..RESERVED", fd, F_SETLK, F_UNLCK, PENDING, 2);
    relay(up2[0]);
    flush_all();
    r2 = fork();
    if (r2 == 0) {
        int f = open(path, O_RDWR);
        sql_shared("reader2", f);
        showlk("reader2: F_GETLK F_WRLCK shared range", f, F_GETLK, F_WRLCK, SHARED_FIRST, SHARED_SIZE);
        showlk("reader2: F_GETLK F_WRLCK RESERVED (writer2 holds it now)", f, F_GETLK, F_WRLCK, RESERVED, 1);
        _exit(0);
    }
    roles[3] = r2;
    reap(r2);
    tell(down2[1]);
    reap(w2);
    tell(down1[1]);
    reap(r1);
    close(fd);
    unlink(path);
}

/* ---- owners --------------------------------------------------------------------------------------------- */

static int thread_fd;

static void *thread_main(void *arg) {
    (void)arg;
    showlk("thread: F_SETLK F_WRLCK 0..9 (the process's own lock)", thread_fd, F_SETLK, F_WRLCK, 0, 10);
    showlk("thread: F_GETLK F_WRLCK 0..9", thread_fd, F_GETLK, F_WRLCK, 0, 10);
    showlk("thread: F_SETLK F_UNLCK 0..4", thread_fd, F_SETLK, F_UNLCK, 0, 5);
    return 0;
}

static void mode_owners(const char *self) {
    int fd = make_file("owners");
    showlk("parent: F_SETLK F_WRLCK 0..9", fd, F_SETLK, F_WRLCK, 0, 10);
    thread_fd = fd;
    pthread_t t;
    if (pthread_create(&t, 0, thread_main, 0) != 0)
        printf("pthread_create failed\n");
    pthread_join(t, 0);
    seen("child3: F_GETLK at 2 (the thread cut it)", 2);
    seen("child3: F_GETLK at 7", 7);

    /* fork: the POSIX lock stays the parent's; the OFD and flock locks belong to the shared open file. */
    int o = open(path, O_RDWR);
    showlk("parent: F_OFD_SETLK F_WRLCK 20..29 on o", o, F_OFD_SETLK, F_WRLCK, 20, 10);
    show_flock("parent: flock(o, LOCK_EX)", o, LOCK_EX);
    flush_all();
    pid_t c = fork();
    if (c == 0) {
        showlk("child1: F_GETLK F_WRLCK 0.. on the inherited fd", fd, F_GETLK, F_WRLCK, 0, 0);
        showlk("child1: F_SETLK F_WRLCK 7..7 on the inherited fd", fd, F_SETLK, F_WRLCK, 7, 1);
        showlk("child1: F_OFD_SETLK F_WRLCK 20..29 on the inherited o", o, F_OFD_SETLK, F_WRLCK, 20, 10);
        show_flock("child1: flock(o, LOCK_EX|LOCK_NB) on the inherited o", o, LOCK_EX | LOCK_NB);
        int mine = open(path, O_RDWR);
        showlk("child1: F_OFD_SETLK F_WRLCK 20..29 on its own open", mine, F_OFD_SETLK, F_WRLCK, 20, 10);
        show_flock("child1: flock(own, LOCK_EX|LOCK_NB)", mine, LOCK_EX | LOCK_NB);
        /* flock and record locks are apart: a record lock on the whole file ignores the flock lock. */
        showlk("child1: F_SETLK F_WRLCK 40.. on its own open (flock is no record lock)", mine, F_SETLK, F_WRLCK, 40, 0);
        _exit(0);
    }
    roles[1] = c;
    reap(c);
    show_flock("parent: flock(o, LOCK_UN)", o, LOCK_UN);
    showlk("parent: F_OFD_SETLK F_UNLCK on o", o, F_OFD_SETLK, F_UNLCK, 0, 0);
    close(o);
    seen("child3: F_GETLK at 7 after the parent closed o", 7);

    /* Any close of the file drops the POSIX locks, also the close of a second open of it. */
    showlk("parent: F_SETLK F_WRLCK 0..9 again", fd, F_SETLK, F_WRLCK, 0, 10);
    int second = open(path, O_RDONLY);
    seen("child3: F_GETLK at 7 before closing a second open", 7);
    close(second);
    seen("child3: F_GETLK at 7 after", 7);

    /* The end of a process and its exec (close-on-exec) release its locks. */
    int up[2], down[2];
    if (pipe(up) || pipe(down))
        return;
    flush_all();
    c = fork();
    if (c == 0) {
        int f = open(path, O_RDWR);
        showlk("child1: F_SETLK F_WRLCK 40..49", f, F_SETLK, F_WRLCK, 40, 10);
        _exit(0);
    }
    roles[1] = c;
    reap(c);
    showlk("parent: F_GETLK F_WRLCK 40.. after child1's end", fd, F_GETLK, F_WRLCK, 40, 0);
    flush_all();
    c = fork();
    if (c == 0) {
        int f = open(path, O_RDWR | O_CLOEXEC);
        showlk("child1: F_SETLK F_WRLCK 50..59 on a close-on-exec fd", f, F_SETLK, F_WRLCK, 50, 10);
        tell(up[1]);
        hear(down[0]);
        char a[16], b[16];
        snprintf(a, sizeof a, "%d", up[1]);
        snprintf(b, sizeof b, "%d", down[0]);
        execl(self, "abi-fslocks", "exec-probe", a, b, (char *)0);
        _exit(3);
    }
    roles[1] = c;
    hear(up[0]);
    showlk("parent: F_GETLK F_WRLCK 50.. before child1's exec", fd, F_GETLK, F_WRLCK, 50, 0);
    tell(down[1]);
    hear(up[0]);
    showlk("parent: F_GETLK F_WRLCK 50.. after it", fd, F_GETLK, F_WRLCK, 50, 0);
    tell(down[1]);
    reap(c);

    /* F_SETLKW ends with EINTR when a signal without SA_RESTART comes. */
    showlk("parent: F_SETLK F_WRLCK 0..9 again", fd, F_SETLK, F_WRLCK, 0, 10);
    flush_all();
    c = fork();
    if (c == 0) {
        struct sigaction sa;
        memset(&sa, 0, sizeof sa);
        sa.sa_handler = on_usr1;
        sigaction(SIGUSR1, &sa, 0);
        int f = open(path, O_RDWR);
        showlk("child1: F_SETLKW F_WRLCK 0..0 (a signal ends the wait)", f, F_SETLKW, F_WRLCK, 0, 1);
        _exit(0);
    }
    roles[1] = c;
    wait_waiters(1);
    kill(c, SIGUSR1);
    reap(c);
    wait_waiters(0);

    /* F_GETLK numbers the holder in the caller's pid namespace: 0 when it is not visible there. */
    int pp[2];
    if (pipe(pp))
        return;
    flush_all();
    c = fork();
    if (c == 0) {
        yes("child1: unshare(CLONE_NEWUSER|CLONE_NEWPID)", unshare(CLONE_NEWUSER | CLONE_NEWPID) == 0);
        flush_all();
        pid_t g = fork();
        if (g == 0) {
            yes("child2: pid 1 in the new namespace", getpid() == 1);
            int f = open(path, O_RDWR);
            showlk("child2: F_GETLK F_WRLCK 5.. (the holder is not visible)", f, F_GETLK, F_WRLCK, 5, 0);
            showlk("child2: F_SETLK F_WRLCK 70..79", f, F_SETLK, F_WRLCK, 70, 10);
            tell(up[1]);
            hear(down[0]);
            _exit(0);
        }
        if (write(pp[1], &g, sizeof g) != (ssize_t)sizeof g)
            _exit(5);
        reap(g);
        _exit(0);
    }
    roles[1] = c;
    pid_t g;
    if (read(pp[0], &g, sizeof g) != (ssize_t)sizeof g)
        printf("no grandchild pid\n");
    roles[2] = g;
    hear(up[0]);
    showlk("parent: F_GETLK F_WRLCK 70.. (child2 in our numbers)", fd, F_GETLK, F_WRLCK, 70, 0);
    tell(down[1]);
    reap(c);

    /* A hard link names the same inode; an unlinked file keeps its locks. */
    char other[112];
    snprintf(other, sizeof other, "%s-link", path);
    yes("link", link(path, other) == 0);
    flush_all();
    c = fork();
    if (c == 0) {
        int f = open(other, O_RDWR);
        showlk("child1: F_GETLK F_WRLCK 5.. through the hard link", f, F_GETLK, F_WRLCK, 5, 0);
        tell(up[1]);
        hear(down[0]);
        showlk("child1: F_GETLK F_WRLCK 5.. after both names went", f, F_GETLK, F_WRLCK, 5, 0);
        _exit(0);
    }
    roles[1] = c;
    hear(up[0]);
    unlink(other);
    unlink(path);
    tell(down[1]);
    reap(c);
    close(fd);
}

/* The exec'd child: its close-on-exec fd went with the exec, and with it the lock. */
static int exec_probe(const char *a, const char *b) {
    int up = atoi(a), down = atoi(b);
    tell(up);
    hear(down);
    return 0;
}

/* ---- proc ----------------------------------------------------------------------------------------------- */

static void mode_proc(void) {
    int fd = make_file("proc");
    showlk("parent: F_SETLK F_WRLCK 0..9", fd, F_SETLK, F_WRLCK, 0, 10);
    proc_locks("one lock");
    fdinfo_locks("fdinfo of fd", fd);
    int d = dup(fd);
    fdinfo_locks("fdinfo of a dup of fd", d);
    close(d);
    proc_locks("after closing the dup (any close drops the POSIX locks)");
    showlk("parent: F_SETLK F_WRLCK 0..9 again", fd, F_SETLK, F_WRLCK, 0, 10);
    int up1[2], down1[2], up2[2], down2[2];
    if (pipe(up1) || pipe(down1) || pipe(up2) || pipe(down2))
        return;
    flush_all();
    pid_t c1 = fork();
    if (c1 == 0) {
        int f = open(path, O_RDWR);
        char out[LINE];
        fmtlk(out, "child1: F_SETLKW F_RDLCK 0..0 (waited)", f, F_SETLKW, F_RDLCK, 0, 1);
        send_line(up1[1], out);
        hear(down1[0]);
        fmtlk(out, "child1: F_SETLK F_UNLCK 0..0", f, F_SETLK, F_UNLCK, 0, 1);
        send_line(up1[1], out);
        hear(down1[0]);
        _exit(0);
    }
    roles[1] = c1;
    wait_waiters(1);
    flush_all();
    pid_t c2 = fork();
    if (c2 == 0) {
        int f = open(path, O_RDWR);
        char out[LINE];
        fmtlk(out, "child2: F_SETLKW F_WRLCK 0..0 (waited behind child1's request)", f, F_SETLKW, F_WRLCK, 0, 1);
        send_line(up2[1], out);
        hear(down2[0]);
        _exit(0);
    }
    roles[2] = c2;
    wait_waiters(2);
    proc_locks("two waiting requests");
    showlk("parent: F_SETLK F_UNLCK 0..9", fd, F_SETLK, F_UNLCK, 0, 10);
    relay(up1[0]);
    wait_waiters(1);
    proc_locks("child1 got its lock, child2 waits for it");
    tell(down1[1]);
    relay(up1[0]);
    relay(up2[0]);
    proc_locks("child2 got its lock");
    tell(down1[1]);
    tell(down2[1]);
    reap(c1);
    reap(c2);
    proc_locks("all children ended");

    /* Several kinds on one file, newest first; fdinfo shows each open file's own. */
    int o = open(path, O_RDWR), o2 = open(path, O_RDWR);
    showlk("parent: F_SETLK F_RDLCK 0..9", fd, F_SETLK, F_RDLCK, 0, 10);
    showlk("parent: F_SETLK F_WRLCK 20..49 via o2", o2, F_SETLK, F_WRLCK, 20, 30);
    showlk("parent: F_OFD_SETLK F_RDLCK 100..199 on o", o, F_OFD_SETLK, F_RDLCK, 100, 100);
    show_flock("parent: flock(o, LOCK_SH)", o, LOCK_SH);
    proc_locks("four locks");
    fdinfo_locks("fdinfo of fd", fd);
    fdinfo_locks("fdinfo of o", o);
    fdinfo_locks("fdinfo of o2", o2);
    showlk("parent: F_SETLK F_WRLCK 10..19 via fd (merges into the lock set via o2)", fd, F_SETLK, F_WRLCK, 10, 10);
    fdinfo_locks("fdinfo of fd after the merge", fd);
    fdinfo_locks("fdinfo of o2 after the merge (the lock keeps its file)", o2);
    showlk("parent: F_SETLK F_RDLCK 10..14 (cuts it)", fd, F_SETLK, F_RDLCK, 10, 5);
    proc_locks("after a merge and a cut");
    close(o2);
    proc_locks("after closing o2 (every POSIX lock goes)");
    close(o);
    proc_locks("after closing o (its OFD and flock locks go)");
    close(fd);
    unlink(path);
}

/* ---- deadlock ------------------------------------------------------------------------------------------ */

/* X (a child) holds byte 0 (an OFD lock when `x_ofd`), children C1..Ck hold bytes 1..k and wait in a chain, Ci
 * for byte i+1 and Ck for byte 0; then X asks for byte 1 with F_SETLKW. Linux's walk follows at most
 * MAX_DEADLK_ITERATIONS + 1 waiting owners and never a request that waits behind an OFD lock (it is not hashed).
 * `waits`: X is expected to wait; the parent then ends it with a signal. */
static void chain(const char *label, int k, int x_ofd, int waits) {
    int up[2], go[2], xgo[2], xline[2];
    if (pipe(up) || pipe(go) || pipe(xgo) || pipe(xline))
        return;
    printf("%s:\n", label);
    flush_all();
    pid_t kids[16];
    pid_t x = fork();
    if (x == 0) {
        struct sigaction sa;
        memset(&sa, 0, sizeof sa);
        sa.sa_handler = on_usr1;
        sigaction(SIGUSR1, &sa, 0);
        int f = open(path, O_RDWR);
        char out[LINE];
        fmtlk(out, "X: byte 0", f, x_ofd ? F_OFD_SETLK : F_SETLK, F_WRLCK, 0, 1);
        if (strcmp(out, "X: byte 0 = 0") != 0)
            _exit(6);
        tell(up[1]);
        hear(xgo[0]);
        fmtlk(out, "  X: F_SETLKW F_WRLCK byte 1", f, F_SETLKW, F_WRLCK, 1, 1);
        send_line(xline[1], out);
        _exit(0);
    }
    hear(up[0]);
    for (int i = 1; i <= k; i++) {
        pid_t c = fork();
        if (c == 0) {
            int f = open(path, O_RDWR);
            struct flock l = {.l_type = F_WRLCK, .l_whence = SEEK_SET, .l_start = i, .l_len = 1};
            if (fcntl(f, F_SETLK, &l) != 0)
                _exit(7);
            tell(up[1]);
            hear(go[0]);
            l.l_start = i < k ? i + 1 : 0;
            _exit(fcntl(f, F_SETLKW, &l) == 0 ? 0 : 8);
        }
        kids[i] = c;
        hear(up[0]);
    }
    for (int i = 1; i <= k; i++)
        tell(go[1]);
    wait_waiters(k);
    tell(xgo[1]);
    if (waits) {
        wait_waiters(k + 1);
        printf("  X waits (%d requests wait on the file)\n", k + 1);
        flush_all();
        kill(x, SIGUSR1);
    }
    relay(xline[0]);
    reap(x);
    for (int i = 1; i <= k; i++)
        reap(kids[i]);
    wait_waiters(0);
    close(up[0]), close(up[1]), close(go[0]), close(go[1]);
    close(xgo[0]), close(xgo[1]), close(xline[0]), close(xline[1]);
}

/* An OFD request is never checked: X holds an OFD lock on byte 0 through `o`; C1 waits behind it for byte 0
 * (not hashed) and C2, which holds byte 5, waits for byte 0 under C1's request (hashed: its blocker is a POSIX
 * request). Through `o` X asks for byte 5: the walk would come from C2 up to X's OFD lock, but Linux does not
 * walk for an OFD caller, so X waits. */
static void ofd_caller(void) {
    int up[2], xgo[2], xline[2];
    if (pipe(up) || pipe(xgo) || pipe(xline))
        return;
    printf("an OFD request behind a circle:\n");
    flush_all();
    pid_t x = fork();
    if (x == 0) {
        struct sigaction sa;
        memset(&sa, 0, sizeof sa);
        sa.sa_handler = on_usr1;
        sigaction(SIGUSR1, &sa, 0);
        int o = open(path, O_RDWR);
        struct flock l = {.l_type = F_WRLCK, .l_whence = SEEK_SET, .l_start = 0, .l_len = 1};
        if (fcntl(o, F_OFD_SETLK, &l) != 0)
            _exit(6);
        tell(up[1]);
        hear(xgo[0]);
        char out[LINE];
        fmtlk(out, "  X: F_OFD_SETLKW F_WRLCK byte 5", o, F_OFD_SETLKW, F_WRLCK, 5, 1);
        send_line(xline[1], out);
        _exit(0);
    }
    hear(up[0]);
    pid_t c1 = fork();
    if (c1 == 0) {
        int f = open(path, O_RDWR);
        struct flock l = {.l_type = F_RDLCK, .l_whence = SEEK_SET, .l_start = 0, .l_len = 1};
        _exit(fcntl(f, F_SETLKW, &l) == 0 ? 0 : 8);
    }
    wait_waiters(1);
    pid_t c2 = fork();
    if (c2 == 0) {
        int f = open(path, O_RDWR);
        struct flock l = {.l_type = F_WRLCK, .l_whence = SEEK_SET, .l_start = 5, .l_len = 1};
        if (fcntl(f, F_SETLK, &l) != 0)
            _exit(7);
        l.l_start = 0;
        _exit(fcntl(f, F_SETLKW, &l) == 0 ? 0 : 8);
    }
    wait_waiters(2);
    proc_locks("  /proc/locks with C2 under C1's request");
    tell(xgo[1]);
    wait_waiters(3);
    printf("  X waits (3 requests wait on the file)\n");
    flush_all();
    kill(x, SIGUSR1);
    relay(xline[0]);
    reap(x);
    reap(c1);
    reap(c2);
    wait_waiters(0);
    close(up[0]), close(up[1]), close(xgo[0]), close(xgo[1]), close(xline[0]), close(xline[1]);
}

static void mode_deadlock(void) {
    int fd = make_file("deadlock");
    chain("two owners", 1, 0, 0);
    chain("three owners", 2, 0, 0);
    chain("twelve owners (the walk's last step)", 11, 0, 0);
    chain("thirteen owners (beyond the walk)", 12, 0, 1);
    chain("two owners, X's byte 0 an OFD lock (the request behind it is not followed)", 1, 1, 1);
    ofd_caller();
    close(fd);
    unlink(path);
}

/* ---- closed --------------------------------------------------------------------------------------------- */

static int race_fd;
static const char *race_label;
static char race_line[LINE];

static void *race_thread(void *arg) {
    (void)arg;
    fmtlk(race_line, race_label, race_fd, F_SETLKW, F_WRLCK, 0, 1);
    return 0;
}

/* A close of the fd while a thread of the same process waits in F_SETLKW on it: the lock it gets goes at once
 * and the call answers EBADF (fcntl_setlk's close race check), so no lock outlives the close. */
static void mode_closed(void) {
    int fd = make_file("closed");
    int up[2], down[2];
    if (pipe(up) || pipe(down))
        return;
    flush_all();
    pid_t c = fork();
    if (c == 0) {
        int f = open(path, O_RDWR);
        showlk("child1: F_SETLK F_WRLCK 0..9", f, F_SETLK, F_WRLCK, 0, 10);
        tell(up[1]);
        hear(down[0]);
        showlk("child1: F_SETLK F_UNLCK 0..9", f, F_SETLK, F_UNLCK, 0, 10);
        _exit(0);
    }
    roles[1] = c;
    hear(up[0]);
    race_fd = fd;
    race_label = "thread: F_SETLKW F_WRLCK 0..0 (its fd was closed meanwhile)";
    pthread_t t;
    if (pthread_create(&t, 0, race_thread, 0) != 0)
        printf("pthread_create failed\n");
    wait_waiters(1);
    printf("parent: close(fd) while the thread waits = %d\n", close(fd));
    flush_all();
    tell(down[1]);
    reap(c);
    pthread_join(t, 0);
    printf("%s\n", race_line);
    seen("child3: F_GETLK at 0 (no lock outlived the close)", 0);
    /* Without a close the same wait keeps its lock. */
    fd = open(path, O_RDWR);
    flush_all();
    c = fork();
    if (c == 0) {
        int f = open(path, O_RDWR);
        showlk("child1: F_SETLK F_WRLCK 0..9", f, F_SETLK, F_WRLCK, 0, 10);
        tell(up[1]);
        hear(down[0]);
        _exit(0);
    }
    roles[1] = c;
    hear(up[0]);
    race_fd = fd;
    race_label = "thread: F_SETLKW F_WRLCK 0..0 (its fd stays open)";
    if (pthread_create(&t, 0, race_thread, 0) != 0)
        printf("pthread_create failed\n");
    wait_waiters(1);
    tell(down[1]);
    reap(c);
    pthread_join(t, 0);
    printf("%s\n", race_line);
    seen("child3: F_GETLK at 0", 0);
    close(fd);
    unlink(path);
}

/* ---- replace -------------------------------------------------------------------------------------------- */

/* /proc/locks lists the newest lock first: a lock replaced in place by one of another type is a new lock (it
 * moves to the top), a merge keeps the lock it merged into, a cut in two adds the copy and the new lock. */
static void mode_replace(void) {
    int fd = make_file("replace");
    showlk("F_SETLK F_WRLCK 0..9", fd, F_SETLK, F_WRLCK, 0, 10);
    showlk("F_SETLK F_WRLCK 20..29", fd, F_SETLK, F_WRLCK, 20, 10);
    showlk("F_SETLK F_RDLCK 40..49", fd, F_SETLK, F_RDLCK, 40, 10);
    proc_locks("three locks, set one after another");
    showlk("F_SETLK F_RDLCK 0..9 (replaces the first in place)", fd, F_SETLK, F_RDLCK, 0, 10);
    proc_locks("after the replace");
    showlk("F_SETLK F_RDLCK 20..29 (replaces the second)", fd, F_SETLK, F_RDLCK, 20, 10);
    showlk("F_SETLK F_RDLCK 10..19 (merges the two)", fd, F_SETLK, F_RDLCK, 10, 10);
    proc_locks("after the merge");
    showlk("F_SETLK F_WRLCK 5..5 (cuts it in two)", fd, F_SETLK, F_WRLCK, 5, 1);
    proc_locks("after the cut");
    showlk("F_SETLK F_UNLCK 25..44 (trims one, cuts another)", fd, F_SETLK, F_UNLCK, 25, 20);
    proc_locks("after the unlock");
    showlk("F_SETLK F_WRLCK 0..49 (replaces and deletes all)", fd, F_SETLK, F_WRLCK, 0, 50);
    proc_locks("after one lock over all");
    close(fd);
    unlink(path);
}

int main(int argc, char **argv) {
    if (argc == 4 && strcmp(argv[1], "exec-probe") == 0)
        return exec_probe(argv[2], argv[3]);
    setvbuf(stdout, 0, _IOLBF, 0);
    pin();
    const char *m = argc > 1 ? argv[1] : "";
    if (strcmp(m, "order") == 0) {
        mode_order();
    } else if (strcmp(m, "sqlite") == 0) {
        mode_sqlite();
    } else if (strcmp(m, "owners") == 0) {
        char self[256];
        ssize_t n = readlink("/proc/self/exe", self, sizeof self - 1);
        if (n < 0) {
            printf("readlink /proc/self/exe: -%s\n", ename(errno));
            return 1;
        }
        self[n] = 0;
        mode_owners(self);
    } else if (strcmp(m, "proc") == 0) {
        mode_proc();
    } else if (strcmp(m, "deadlock") == 0) {
        mode_deadlock();
    } else if (strcmp(m, "closed") == 0) {
        mode_closed();
    } else if (strcmp(m, "replace") == 0) {
        mode_replace();
    } else {
        printf("usage: abi-fslocks order|sqlite|owners|proc|deadlock|closed|replace\n");
        return 2;
    }
    printf("fslocks %s: done\n", m);
    return 0;
}

/* RV-8: resource limits that act (CachyOS is the oracle).
 *  fsize: RLIMIT_FSIZE 10 on a regular file: a write across it is cut, one at it is EFBIG with SIGXFSZ (blocked:
 *         pending; default: the end by SIGXFSZ), truncate and ftruncate past it too, a pipe is not bounded;
 *         sendfile checks what it read (cut, then SIGXFSZ for the rest; nothing at the input's end), and a
 *         fallocate mode the file system refuses is EOPNOTSUPP before the limit.
 *  cpu:   RLIMIT_CPU 1 s soft, 2 s hard on a spinning child that handles SIGXCPU: one SIGXCPU at 1 s, after which
 *         getrlimit shows the soft value moved to 2, then SIGKILL at 2 s; without a handler SIGXCPU ends it, also
 *         in a child forked after the limit was set.
 *  nproc: RLIMIT_NPROC below the uid's tasks: fork is EAGAIN (the uid is not root; the harness runs as 1000). */
#include "abi.h"
#include <fcntl.h>
#include <linux/falloc.h>
#include <signal.h>
#include <sys/resource.h>
#include <sys/wait.h>

static void ends(const char *label, int st) {
    if (WIFSIGNALED(st))
        printf("%s: ended by %s\n", label, strsignal(WTERMSIG(st)));
    else
        printf("%s: exit %d\n", label, WEXITSTATUS(st));
}

/* Whether a SIGXFSZ is pending, which is then taken. */
static void xfsz(const char *label) {
    sigset_t s;
    sigemptyset(&s);
    sigaddset(&s, SIGXFSZ);
    struct timespec now = {0, 0};
    printf("%s: SIGXFSZ %s\n", label, sigtimedwait(&s, 0, &now) == SIGXFSZ ? "sent" : "not sent");
}

static void lim(int res, rlim_t cur, rlim_t max) {
    struct rlimit r = {cur, max};
    if (setrlimit(res, &r))
        printf("setrlimit %d: %s\n", res, ename(errno));
}

static int fsize(void) {
    char path[64];
    snprintf(path, sizeof path, "/tmp/abi-rlimits-%d", getpid());
    int fd = open(path, O_RDWR | O_CREAT | O_TRUNC, 0600);
    char spath[72];
    snprintf(spath, sizeof spath, "%s-src", path);
    int src = open(spath, O_RDWR | O_CREAT | O_TRUNC, 0600);
    write(src, "0123456789abcdef", 16);
    lim(RLIMIT_FSIZE, 10, RLIM_INFINITY);
    sigset_t s;
    sigemptyset(&s);
    sigaddset(&s, SIGXFSZ);
    sigprocmask(SIG_BLOCK, &s, 0);
    SYS("write 16 across the limit", SYS_write, fd, "0123456789abcdef", 16);
    SYS("write 1 at the limit", SYS_write, fd, "x", 1);
    SYS("write 0 at the limit", SYS_write, fd, "x", 0);
    SYS("pwrite 5 at 8", SYS_pwrite64, fd, "abcde", 5, 8);
    SYS("ftruncate 10", SYS_ftruncate, fd, 10);
    SYS("ftruncate 11", SYS_ftruncate, fd, 11);
    SYS("truncate 11", SYS_truncate, path, 11);
    SYS("ftruncate 3", SYS_ftruncate, fd, 3);
    sigset_t p;
    sigpending(&p);
    printf("SIGXFSZ pending: %s\n", sigismember(&p, SIGXFSZ) ? "yes" : "no");
    xfsz("taken");
    SYS("fallocate ZERO_RANGE to 20", SYS_fallocate, fd, FALLOC_FL_ZERO_RANGE, 0, 20);
    xfsz("fallocate ZERO_RANGE");
    SYS("fallocate 0 to 20", SYS_fallocate, fd, 0, 0, 20);
    xfsz("fallocate 0");
    SYS("ftruncate 0", SYS_ftruncate, fd, 0);
    SYS("lseek 0", SYS_lseek, fd, 0, SEEK_SET);
    off_t at = 0;
    SYS("sendfile 16 across the limit", SYS_sendfile, fd, src, &at, 16);
    xfsz("sendfile across");
    SYS("sendfile 1 at the limit", SYS_sendfile, fd, src, &at, 1);
    xfsz("sendfile at the limit");
    at = 16;
    SYS("sendfile at the input's end", SYS_sendfile, fd, src, &at, 16);
    xfsz("sendfile at the input's end");
    int pp[2];
    pipe(pp);
    SYS("pipe write 16", SYS_write, pp[1], "0123456789abcdef", 16);
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) {
        sigprocmask(SIG_UNBLOCK, &s, 0);
        signal(SIGXFSZ, SIG_DFL);
        pwrite(fd, "x", 1, 20);
        _exit(0);
    }
    int st;
    waitpid(c, &st, 0);
    ends("unblocked writer past the limit", st);
    unlink(path);
    unlink(spath);
    return 0;
}

static volatile sig_atomic_t xcpu;
static volatile rlim_t soft_seen;
static void on_xcpu(int sig) {
    (void)sig;
    struct rlimit r;
    getrlimit(RLIMIT_CPU, &r);
    soft_seen = r.rlim_cur;
    xcpu++;
}

static void spin(void) {
    for (;;)
        __asm__ volatile("" ::: "memory");
}

static int cpu(void) {
    int p[2];
    pipe(p);
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) {
        signal(SIGXCPU, on_xcpu);
        lim(RLIMIT_CPU, 1, 2);
        int seen = 0;
        for (;;) {
            if (xcpu != seen) {
                seen = xcpu;
                char b[2] = {(char)seen, (char)soft_seen};
                write(p[1], b, 2);
            }
        }
    }
    close(p[1]);
    char b[2];
    int n = 0;
    while (read(p[0], b, 2) == 2)
        printf("SIGXCPU %d, soft limit then %d s\n", ++n, b[1]);
    int st;
    waitpid(c, &st, 0);
    ends("handled SIGXCPU", st);
    c = fork();
    if (c == 0) {
        lim(RLIMIT_CPU, 1, 2);
        spin();
    }
    waitpid(c, &st, 0);
    ends("default SIGXCPU", st);
    /* The limit set before a fork holds in the child (the shell's `ulimit -t` before it starts a program). */
    c = fork();
    if (c == 0) {
        lim(RLIMIT_CPU, 1, 2);
        pid_t g = fork();
        if (g == 0)
            spin();
        int gs;
        waitpid(g, &gs, 0);
        ends("child of a limited parent", gs);
        _exit(0);
    }
    waitpid(c, &st, 0);
    ends("limited parent", st);
    return 0;
}

static int nproc(void) {
    lim(RLIMIT_NPROC, 0, 0);
    pid_t c = fork();
    if (c == 0)
        _exit(0);
    if (c < 0)
        printf("fork under RLIMIT_NPROC 0 = -%s\n", ename(errno));
    else
        waitpid(c, 0, 0), printf("fork under RLIMIT_NPROC 0 = a child\n");
    return 0;
}

int main(int argc, char **argv) {
    setvbuf(stdout, 0, _IONBF, 0);
    if (argc > 1 && strcmp(argv[1], "fsize") == 0)
        return fsize();
    if (argc > 1 && strcmp(argv[1], "cpu") == 0)
        return cpu();
    if (argc > 1 && strcmp(argv[1], "nproc") == 0)
        return nproc();
    printf("usage: abi-rlimits fsize|cpu|nproc\n");
    return 2;
}

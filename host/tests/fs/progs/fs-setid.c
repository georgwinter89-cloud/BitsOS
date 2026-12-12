/* STB: what a program sees of its ids after execve, one line: the real, effective, saved and fs ids, AT_SECURE
 * and the dumpable flag (ktest fs.setid.exec runs set-id copies of it as uid 1000). Its other modes set up the
 * cases Linux's set-id exec decides beyond the file's bits; each prints one line:
 *   show-pdeath | show-map        the parent-death signal / whether the mmap area lies high (RLIMIT_STACK clamped)
 *   hold                          the address of a static buffer, then the buffer after one byte on stdin
 *   pdeath <prog>                 PR_SET_PDEATHSIG SIGUSR1, then <prog> show-pdeath
 *   mem <prog>                    opens /proc/<child>/mem before the child runs <prog> hold, then reads and writes it
 *   euid0 <prog>                  (root) real ids 1000, effective uid 0, then <prog>
 *   foreign <dir>                 (root) <dir> kept open, a new mount namespace, uid 1000, then <dir>/suid by fd
 *   userns <prog> <dir>           (root) a child makes a user and mount namespace with a tmpfs on <dir> holding a
 *                                 set-uid copy of <prog>; this process enters that mount namespace (staying in the
 *                                 initial user namespace), becomes uid 1000 and runs the copy */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <sched.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/auxv.h>
#include <sys/fsuid.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/wait.h>

static char secret[16] = "SECRET";

static int die(const char *what) {
    printf("%s failed: %s\n", what, strerror(errno));
    return 1;
}

static int show_ids(void) {
    uid_t r = 1, e = 1, s = 1;
    gid_t gr = 1, ge = 1, gs = 1;
    getresuid(&r, &e, &s);
    getresgid(&gr, &ge, &gs);
    int fsuid = setfsuid(-1), fsgid = setfsgid(-1);
    unsigned long secure = getauxval(AT_SECURE);
    int dump = prctl(PR_GET_DUMPABLE);
    printf("uid=%u,%u,%u,%d gid=%u,%u,%u,%d secure=%lu dumpable=%d\n", r, e, s, fsuid, gr, ge, gs, fsgid, secure, dump);
    return 0;
}

static int to_user(void) {
    if (setgroups(0, NULL) != 0) return die("setgroups");
    if (setresgid(1000, 1000, 1000) != 0) return die("setresgid");
    if (setresuid(1000, 1000, 1000) != 0) return die("setresuid");
    return 0;
}

static int write_file(const char *path, const char *text) {
    int fd = open(path, O_WRONLY);
    if (fd < 0) return die(path);
    ssize_t n = write(fd, text, strlen(text));
    close(fd);
    return n == (ssize_t)strlen(text) ? 0 : die(path);
}

static int copy_setuid(const char *from, const char *to) {
    int in = open(from, O_RDONLY), out = open(to, O_WRONLY | O_CREAT | O_TRUNC, 0700);
    if (in < 0 || out < 0) return die("open for the copy");
    char b[65536];
    ssize_t n;
    while ((n = read(in, b, sizeof b)) > 0)
        if (write(out, b, n) != n) return die("write the copy");
    if (n < 0 || fchmod(out, 04755) != 0) return die("copy");
    close(in);
    close(out);
    return 0;
}

/* Hex digits after "addr=" (the host's glibc headers would bind strtoul to a C23 name musl does not have). */
static unsigned long hex(const char *s) {
    unsigned long v = 0;
    for (; *s; s++) {
        int d = *s >= '0' && *s <= '9' ? *s - '0' : *s >= 'a' && *s <= 'f' ? *s - 'a' + 10 : -1;
        if (d < 0) break;
        v = v * 16 + d;
    }
    return v;
}

/* Bytes a descriptor still gives, read from the start; with `secure`, whether they hold AT_SECURE = 1 (auxv). */
static long drain(int fd, int *secure) {
    static unsigned long b[8192];
    ssize_t n = pread(fd, b, sizeof b, 0);
    if (n < 0) return -errno;
    if (secure)
        for (ssize_t i = 0; i + 1 < n / (ssize_t)sizeof b[0]; i += 2)
            if (b[i] == AT_SECURE && b[i + 1] == 1) *secure = 1;
    return n;
}

static int mem(const char *prog) {
    int go[2], out[2], in[2];
    if (pipe(go) || pipe(out) || pipe(in)) return die("pipe");
    pid_t c = fork();
    if (c < 0) return die("fork");
    if (c == 0) {
        char x;
        if (read(go[0], &x, 1) != 1) _exit(3);
        dup2(out[1], 1);
        dup2(in[0], 0);
        execl(prog, prog, "hold", (char *)0);
        _exit(4);
    }
    char path[64];
    snprintf(path, sizeof path, "/proc/%d/mem", c);
    int fd = open(path, O_RDWR);
    if (fd < 0) return die("open /proc/<child>/mem before the exec");
    /* The files that show the memory, opened before the exec too: none may show the set-uid image's. */
    const char *shown[] = {"maps", "environ", "auxv"};
    int sfd[3];
    for (int i = 0; i < 3; i++) {
        snprintf(path, sizeof path, "/proc/%d/%s", c, shown[i]);
        sfd[i] = open(path, O_RDONLY);
        if (sfd[i] < 0) return die(path);
    }
    if (write(go[1], "g", 1) != 1) return die("go");
    char line[128] = {0};
    FILE *f = fdopen(out[0], "r");
    if (!f || !fgets(line, sizeof line, f)) return die("the child's address");
    unsigned long addr = hex(line + 5);
    char got[8] = {0};
    ssize_t r = pread(fd, got, 6, addr);
    int rerr = r < 0 ? errno : 0;
    ssize_t w = pwrite(fd, "HACKED", 6, addr);
    int werr = w < 0 ? errno : 0;
    int secure = 0;
    long maps = drain(sfd[0], NULL), env = drain(sfd[1], NULL), aux = drain(sfd[2], &secure);
    if (write(in[1], "x", 1) != 1) return die("the child's byte");
    if (!fgets(line, sizeof line, f)) return die("the child's buffer");
    waitpid(c, NULL, 0);
    line[strcspn(line, "\n")] = 0;
    printf("shown maps=%ld environ=%ld auxv=%ld secure=%d\n", maps, env, aux, secure);
    printf("mem read=%zd/%d write=%zd/%d %s\n", r, rerr, w, werr, line);
    return 0;
}

static int userns(const char *prog, const char *dir) {
    int ready[2], hold[2];
    if (pipe(ready) || pipe2(hold, O_CLOEXEC)) return die("pipe");
    pid_t c = fork();
    if (c < 0) return die("fork");
    if (c == 0) {
        char to[512], x;
        close(hold[1]);
        if (unshare(CLONE_NEWUSER | CLONE_NEWNS) != 0) _exit(die("unshare"));
        if (write_file("/proc/self/setgroups", "deny") || write_file("/proc/self/uid_map", "0 0 1") || write_file("/proc/self/gid_map", "0 0 1")) _exit(1);
        if (mount("none", dir, "tmpfs", 0, NULL) != 0) _exit(die("mount"));
        snprintf(to, sizeof to, "%s/s", dir);
        if (copy_setuid(prog, to)) _exit(1);
        if (write(ready[1], "r", 1) != 1) _exit(5);
        if (read(hold[0], &x, 1) < 0) _exit(6);
        _exit(0);
    }
    char x, path[64], to[512];
    close(hold[0]);
    if (read(ready[0], &x, 1) != 1) return die("the child's namespace");
    snprintf(path, sizeof path, "/proc/%d/ns/mnt", c);
    int ns = open(path, O_RDONLY | O_CLOEXEC);
    if (ns < 0) return die(path);
    if (setns(ns, CLONE_NEWNS) != 0) return die("setns");
    if (to_user()) return 1;
    snprintf(to, sizeof to, "%s/s", dir);
    execl(to, to, (char *)0);
    return die("exec the copy");
}

int main(int argc, char **argv) {
    const char *m = argc > 1 ? argv[1] : "";
    if (!strcmp(m, "show-pdeath")) {
        int s = -1;
        prctl(PR_GET_PDEATHSIG, &s);
        printf("pdeath=%d\n", s);
        return 0;
    }
    if (!strcmp(m, "show-map")) {
        void *p = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (p == MAP_FAILED) return die("mmap");
        printf("map=%s\n", (unsigned long)p >= (1UL << 46) ? "high" : "low");
        return 0;
    }
    if (!strcmp(m, "hold")) {
        char x;
        printf("addr=%lx\n", (unsigned long)secret);
        fflush(stdout);
        if (read(0, &x, 1) != 1) return 1;
        printf("buf=%.6s\n", secret);
        return 0;
    }
    if (!strcmp(m, "pdeath") && argc > 2) {
        if (prctl(PR_SET_PDEATHSIG, SIGUSR1) != 0) return die("PR_SET_PDEATHSIG");
        execl(argv[2], argv[2], "show-pdeath", (char *)0);
        return die("exec");
    }
    if (!strcmp(m, "mem") && argc > 2) return mem(argv[2]);
    if (!strcmp(m, "euid0") && argc > 2) {
        if (setgroups(0, NULL) != 0 || setresgid(1000, 1000, 1000) != 0 || setresuid(1000, 0, 0) != 0) return die("setres*id");
        execl(argv[2], argv[2], (char *)0);
        return die("exec");
    }
    if (!strcmp(m, "foreign") && argc > 2) {
        int d = open(argv[2], O_PATH | O_DIRECTORY);
        if (d < 0) return die(argv[2]);
        if (unshare(CLONE_NEWNS) != 0) return die("unshare");
        if (to_user()) return 1;
        char *av[] = {"suid", NULL}, *ev[] = {NULL};
        syscall(SYS_execveat, d, "suid", av, ev, 0);
        return die("execveat");
    }
    if (!strcmp(m, "userns") && argc > 3) return userns(argv[2], argv[3]);
    return show_ids();
}

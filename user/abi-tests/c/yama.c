/* RV-2: Yama's ptrace_scope 1 (CachyOS's default) for the attach-mode accesses: process_vm_readv,
 * /proc/<pid>/mem, /proc/<pid>/personality (refused at the read, as `lock_trace`) and pidfd_getfd. Two children of this program, a reader R and a server S (siblings): the parent
 * may attach to S, R only while S named it (or an ancestor of it, or anyone) with PR_SET_PTRACER; clearing it
 * ends that; an unknown pid is EINVAL; the relation stays across S's execve and is not given to S's fork; a
 * child may not attach to its parent. Run as uid 1000 (as root CAP_SYS_PTRACE passes everything). */
#include "abi.h"
#include <fcntl.h>
#include <signal.h>
#include <sys/prctl.h>
#include <sys/uio.h>
#include <sys/wait.h>

#define NO_PID 0x3ffffff0

static char secret[8] = "nothing";

static void put(int fd, const void *p, size_t n) {
    if (write(fd, p, n) != (ssize_t)n)
        _exit(3);
}
static void get(int fd, void *p, size_t n) {
    if (read(fd, p, n) != (ssize_t)n)
        _exit(4);
}

static long attach_read(pid_t pid, uint64_t addr) {
    char buf[8];
    struct iovec l = {buf, 8}, r = {(void *)addr, 8};
    long n = syscall(SYS_process_vm_readv, pid, &l, 1, &r, 1, 0);
    if (n < 0)
        return -errno;
    return n == 8 && memcmp(buf, "S-SECRET", 8) == 0 ? 1 : 0;
}
static long mem_open(pid_t pid) {
    char path[48];
    snprintf(path, sizeof path, "/proc/%d/mem", pid);
    int fd = open(path, O_RDONLY);
    if (fd < 0)
        return -errno;
    close(fd);
    return 1;
}
static long personality_read(pid_t pid) {
    char path[48], b[16];
    snprintf(path, sizeof path, "/proc/%d/personality", pid);
    int fd = open(path, O_RDONLY);
    if (fd < 0)
        return -errno;
    long r = read(fd, b, sizeof b) > 0 ? 1 : -errno;
    close(fd);
    return r;
}
static long getfd(pid_t pid) {
    int pfd = (int)syscall(SYS_pidfd_open, pid, 0);
    if (pfd < 0)
        return -errno;
    long fd = syscall(SYS_pidfd_getfd, pfd, 0, 0);
    long r = fd < 0 ? -errno : 1;
    if (fd >= 0)
        close((int)fd);
    close(pfd);
    return r;
}

/* The server: 'a' its secret's address, 't' PR_SET_PTRACER with a following pid, 'x' execve of itself, 'f' a
 * fork that waits (its pid back; 'k' ends it), 'q' the end. Every answer is 8 bytes. */
static void serve(int in, int out) {
    memcpy(secret, "S-SECRET", 8);
    pid_t kid = 0;
    char c;
    while (read(in, &c, 1) == 1) {
        int64_t a = 0;
        if (c == 'a') {
            a = (int64_t)(uintptr_t)secret;
        } else if (c == 't') {
            int64_t who;
            get(in, &who, 8);
            a = prctl(PR_SET_PTRACER, (unsigned long)who, 0, 0, 0) == 0 ? 0 : -errno;
        } else if (c == 'x') {
            char i[16], o[16];
            snprintf(i, sizeof i, "%d", in);
            snprintf(o, sizeof o, "%d", out);
            char *argv[] = {"abi-yama", "serve", i, o, 0};
            execv("/proc/self/exe", argv);
            a = -errno;
        } else if (c == 'f') {
            kid = fork();
            if (kid == 0) {
                for (;;)
                    pause();
            }
            a = kid;
        } else if (c == 'k') {
            kill(kid, SIGKILL);
            waitpid(kid, 0, 0);
        } else if (c == 'q') {
            _exit(0);
        }
        put(out, &a, 8);
    }
    _exit(1);
}

/* The reader: a command letter, a pid and an address; the result back. */
static void reader(int in, int out) {
    char c;
    while (read(in, &c, 1) == 1) {
        int64_t pid, addr, r = 0;
        if (c == 'q')
            _exit(0);
        get(in, &pid, 8);
        get(in, &addr, 8);
        if (c == 'r')
            r = attach_read((pid_t)pid, (uint64_t)addr);
        else if (c == 'm')
            r = mem_open((pid_t)pid);
        else if (c == 'g')
            r = getfd((pid_t)pid);
        else if (c == 'n')
            r = personality_read((pid_t)pid);
        else if (c == 'p')
            r = attach_read(getppid(), (uint64_t)addr);
        put(out, &r, 8);
    }
    _exit(1);
}

struct peer {
    pid_t pid;
    int in, out;
};

static struct peer start(int server) {
    int down[2], up[2];
    if (pipe(down) || pipe(up))
        _exit(5);
    pid_t p = fork();
    if (p == 0) {
        close(down[1]);
        close(up[0]);
        if (server)
            serve(down[0], up[1]);
        reader(down[0], up[1]);
    }
    close(down[0]);
    close(up[1]);
    return (struct peer){p, down[1], up[0]};
}

static int64_t ask(struct peer *p, char c, int64_t a, int64_t b, int args) {
    put(p->in, &c, 1);
    if (args >= 1)
        put(p->in, &a, 8);
    if (args >= 2)
        put(p->in, &b, 8);
    int64_t r;
    get(p->out, &r, 8);
    return r;
}

static void tell(struct peer *p, char c) {
    put(p->in, &c, 1);
}

static void show_n(const char *label, int64_t r) {
    if (r < 0)
        printf("%s = -%s\n", label, ename((int)-r));
    else
        printf("%s = %lld\n", label, (long long)r);
}

static void show_r(const char *label, int64_t r) {
    if (r < 0)
        printf("%s = -%s\n", label, ename((int)-r));
    else
        printf("%s = %s\n", label, r == 1 ? "yes" : "no");
}

/* What R may do to `target` (the secret at `addr`). */
static void reader_sees(struct peer *r, const char *what, pid_t target, int64_t addr) {
    char l[96];
    snprintf(l, sizeof l, "%s: process_vm_readv", what);
    show_r(l, ask(r, 'r', target, addr, 2));
    snprintf(l, sizeof l, "%s: /proc/pid/mem", what);
    show_r(l, ask(r, 'm', target, 0, 2));
    snprintf(l, sizeof l, "%s: pidfd_getfd", what);
    show_r(l, ask(r, 'g', target, 0, 2));
    snprintf(l, sizeof l, "%s: /proc/pid/personality", what);
    show_r(l, ask(r, 'n', target, 0, 2));
}

int main(int argc, char **argv) {
    if (argc == 4 && strcmp(argv[1], "serve") == 0) {
        int64_t ready = 0;
        put(atoi(argv[3]), &ready, 8);
        serve(atoi(argv[2]), atoi(argv[3]));
    }
    setvbuf(stdout, 0, _IONBF, 0);
    printf("uid 0: %s\n", getuid() == 0 ? "yes" : "no");
    struct peer s = start(1), r = start(0);
    int64_t addr = ask(&s, 'a', 0, 0, 0);
    show_r("parent: process_vm_readv of its child", attach_read(s.pid, (uint64_t)addr));
    show_r("parent: /proc/pid/mem of its child", mem_open(s.pid));
    show_r("parent: /proc/pid/personality of its child", personality_read(s.pid));
    reader_sees(&r, "sibling", s.pid, addr);
    show_r("child: process_vm_readv of its parent", ask(&r, 'p', 0, (int64_t)(uintptr_t)secret, 2));

    show_n("PR_SET_PTRACER(sibling)", ask(&s, 't', r.pid, 0, 1));
    reader_sees(&r, "named tracer", s.pid, addr);
    show_n("PR_SET_PTRACER(0)", ask(&s, 't', 0, 0, 1));
    reader_sees(&r, "cleared", s.pid, addr);
    show_n("PR_SET_PTRACER(no such pid)", ask(&s, 't', NO_PID, 0, 1));
    show_n("PR_SET_PTRACER(parent)", ask(&s, 't', getpid(), 0, 1));
    reader_sees(&r, "descendant of the named tracer", s.pid, addr);
    show_n("PR_SET_PTRACER(ANY)", ask(&s, 't', (int64_t)PR_SET_PTRACER_ANY, 0, 1));
    reader_sees(&r, "anyone", s.pid, addr);

    pid_t kid = (pid_t)ask(&s, 'f', 0, 0, 0);
    reader_sees(&r, "the fork of a process that allows anyone", kid, addr);
    ask(&s, 'k', 0, 0, 0);
    ask(&s, 'x', 0, 0, 0);
    int64_t after = ask(&s, 'a', 0, 0, 0);
    reader_sees(&r, "after execve", s.pid, after);

    tell(&s, 'q');
    tell(&r, 'q');
    waitpid(s.pid, 0, 0);
    waitpid(r.pid, 0, 0);
    return 0;
}

/* Helpers of abi-fslocks (fslocks.c): roles for pids, the test file, lock calls printed as one line, the test
 * file's lines of /proc/locks and fdinfo, pipe handshakes. Included once, by fslocks.c (after _GNU_SOURCE). */
#ifndef FSLOCKS_H
#define FSLOCKS_H
#include "abi.h"
#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <sys/wait.h>

static char path[96];
static char devino[64];
static pid_t roles[4];
static const char *role_names[4] = {"parent", "child1", "child2", "child3"};

static const char *role(long pid) {
    for (int i = 0; i < 4; i++)
        if (roles[i] && roles[i] == pid)
            return role_names[i];
    return pid == -1 ? "-1" : pid == 0 ? "0" : "other";
}

static void pin(void) {
    cpu_set_t s;
    CPU_ZERO(&s);
    CPU_SET(0, &s);
    if (sched_setaffinity(0, sizeof s, &s) != 0)
        printf("sched_setaffinity failed\n");
}

static int make_file(const char *what) {
    snprintf(path, sizeof path, "/tmp/abi-fslocks-%s-%d", what, (int)getpid());
    int fd = open(path, O_RDWR | O_CREAT | O_TRUNC, 0600);
    struct stat st;
    fstat(fd, &st);
    snprintf(devino, sizeof devino, "%02x:%02x:%lu", major(st.st_dev), minor(st.st_dev), (unsigned long)st.st_ino);
    roles[0] = getpid();
    return fd;
}

#define LINE 256

/* fcntl with a struct flock; the answer as one line ("type T start S len L pid ROLE" for the getters). */
static void fmtlk(char *out, const char *label, int fd, int cmd, short type, off_t start, off_t len) {
    struct flock l;
    memset(&l, 0, sizeof l);
    l.l_type = type;
    l.l_whence = SEEK_SET;
    l.l_start = start;
    l.l_len = len;
    long r = fcntl(fd, cmd, &l);
    if (r < 0)
        snprintf(out, LINE, "%s = -%s", label, ename(errno));
    else if ((cmd == F_GETLK || cmd == F_OFD_GETLK) && l.l_type == F_UNLCK)
        snprintf(out, LINE, "%s = %ld: none", label, r);
    else if (cmd == F_GETLK || cmd == F_OFD_GETLK)
        snprintf(out, LINE, "%s = %ld: type %d start %ld len %ld pid %s", label, r, l.l_type, (long)l.l_start, (long)l.l_len, role(l.l_pid));
    else
        snprintf(out, LINE, "%s = %ld", label, r);
}

static void showlk(const char *label, int fd, int cmd, short type, off_t start, off_t len) {
    char out[LINE];
    fmtlk(out, label, fd, cmd, type, start, len);
    printf("%s\n", out);
    fflush(stdout);
}

/* A child that waits in a lock call hands its line to the parent, which prints it in its own order. */
static void send_line(int fd, const char *line) {
    char buf[LINE];
    memset(buf, 0, sizeof buf);
    snprintf(buf, sizeof buf, "%s", line);
    if (write(fd, buf, sizeof buf) != (ssize_t)sizeof buf)
        _exit(4);
}

static void relay(int fd) {
    char buf[LINE];
    if (read(fd, buf, sizeof buf) != (ssize_t)sizeof buf) {
        printf("relay failed\n");
        return;
    }
    buf[LINE - 1] = 0;
    printf("%s\n", buf);
    fflush(stdout);
}

static void show_flock(const char *label, int fd, int op) {
    long r = flock(fd, op);
    if (r < 0)
        printf("%s = -%s\n", label, ename(errno));
    else
        printf("%s = %ld\n", label, r);
    fflush(stdout);
}

/* A line of /proc/locks or fdinfo for the test file, with the pid as its role and dev:ino as F; 0 when the line
 * is about another file. `skip_id`: leave out the leading "N: " (its number depends on every lock of the host). */
static int masked(const char *line, int skip_id, char *out, size_t n) {
    char key[80];
    snprintf(key, sizeof key, " %s ", devino);
    const char *at = strstr(line, key);
    if (!at)
        return 0;
    const char *pid_end = at;
    const char *pid_start = pid_end;
    while (pid_start > line && pid_start[-1] != ' ')
        pid_start--;
    const char *from = line;
    if (skip_id) {
        const char *colon = strstr(line, ": ");
        if (colon && colon < pid_start)
            from = colon + 2;
    }
    char pid[24];
    size_t pl = (size_t)(pid_end - pid_start) < sizeof pid - 1 ? (size_t)(pid_end - pid_start) : sizeof pid - 1;
    memcpy(pid, pid_start, pl);
    pid[pl] = 0;
    snprintf(out, n, "%.*s%s F %s", (int)(pid_start - from), from, role(strtol(pid, 0, 10)), at + strlen(key));
    size_t l = strlen(out);
    if (l && out[l - 1] == '\n')
        out[l - 1] = 0;
    return 1;
}

/* The test file's lines of /proc/locks. */
static void proc_locks(const char *label) {
    printf("%s:\n", label);
    FILE *f = fopen("/proc/locks", "r");
    if (!f) {
        printf("  /proc/locks: -%s\n", ename(errno));
        return;
    }
    char line[256], out[256];
    while (fgets(line, sizeof line, f))
        if (masked(line, 1, out, sizeof out))
            printf("  %s\n", out);
    fclose(f);
    fflush(stdout);
}

/* The "lock:" lines of fdinfo of our `fd` (their numbers count from 1 for each fd: kept). */
static void fdinfo_locks(const char *label, int fd) {
    char p[64];
    snprintf(p, sizeof p, "/proc/self/fdinfo/%d", fd);
    printf("%s:\n", label);
    FILE *f = fopen(p, "r");
    if (!f) {
        printf("  %s: -%s\n", p, ename(errno));
        return;
    }
    char line[256], out[256];
    int n = 0;
    while (fgets(line, sizeof line, f)) {
        if (strncmp(line, "lock:\t", 6) != 0)
            continue;
        n++;
        if (masked(line + 6, 0, out, sizeof out))
            printf("  lock: %s\n", out);
        else
            printf("  lock: (another file)\n");
    }
    if (n == 0)
        printf("  no lock lines\n");
    fclose(f);
    fflush(stdout);
}

/* Waits until `n` requests wait on the test file (its "->" lines in /proc/locks). */
static void wait_waiters(int n) {
    for (int i = 0; i < 20000; i++) {
        FILE *f = fopen("/proc/locks", "r");
        if (!f)
            break;
        char line[256], out[256];
        int got = 0;
        while (fgets(line, sizeof line, f))
            if (strstr(line, "-> ") && masked(line, 1, out, sizeof out))
                got++;
        fclose(f);
        if (got == n)
            return;
        usleep(500);
    }
    printf("no %d waiting requests on the file\n", n);
}

static void tell(int fd) {
    if (write(fd, "x", 1) != 1)
        printf("sync write failed\n");
}

static void hear(int fd) {
    char x;
    if (read(fd, &x, 1) != 1)
        printf("sync read failed\n");
}

static void reap(pid_t c) {
    int st;
    waitpid(c, &st, 0);
    if (!WIFEXITED(st) || WEXITSTATUS(st) != 0)
        printf("a child ended badly\n");
}

static void flush_all(void) {
    fflush(stdout);
}

/* What a fresh child sees at `start` (one byte, F_GETLK F_WRLCK). */
static void seen(const char *label, off_t start) {
    flush_all();
    pid_t c = fork();
    if (c == 0) {
        int f = open(path, O_RDWR);
        showlk(label, f, F_GETLK, F_WRLCK, start, 1);
        _exit(0);
    }
    roles[3] = c;
    reap(c);
}

static void on_usr1(int s) {
    (void)s;
}

#endif

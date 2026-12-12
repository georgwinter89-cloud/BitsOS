/* W67 (JM): the Steam jam of 03.12.2026, small, for host/tests/fs/55-jam.sh. Steam set up its download's files on
 * /data at about 28 MB/s while the page cache filled memory and the reclaimer ran without pause: dozens of threads of
 * one program (one address space) creating, writing, renaming over and removing files in one folder, setting their
 * times and modes, with a file mapped shared and chunks read back into fresh memory. This program does that on <dir>
 * after filling the cache with a file larger than memory, while a second process (the "desktop") creates, stats,
 * renames and removes a small file of its own on the same file system again and again.
 *
 * Usage: fs-jam <dir> <fill MiB> <jam seconds> <threads> <MB/s>
 * Output (one line each, read by the scenario): `jam: fill ...`, `jam: writers ...`, `jam: desk ...`, and
 * `jam: error <what> errno=<n>` for the first call that failed (exit 1). `max_us`: the longest desktop call, the wait
 * the scenario bounds; `gap_ops`: the most writer steps that finished during one desktop call.
 *
 * Built by xtask with the self-contained musl and the host's headers (host/xtask/src/image.rs): pthread_create
 * and pthread_join only with default attributes (pthread_t is a long in both). */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define CHUNK (64 << 10)
#define MAP_BYTES (32 << 20)
#define FINALS 32 /* final names per writer: from the 33rd file on, a rename replaces an older file */
#define MAX_THREADS 64
#define READ_BYTES (256 << 10)

struct shared {
    long writer_ops, bytes, renames, replaced, unlinks, touches, max_call_ns;
    long desk_calls, desk_max_ns, desk_gap_ops;
    int stop, failed;
    char error[160];
};

static struct shared *sh;
static const char *dir;
static long rate_bps;
static long next_ns; /* the pacing clock of all writers (token bucket by time) */
static char *map;
static long fill_mib;
static int fill_fd = -1;

static long now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000000000L + t.tv_nsec;
}

static void fail(const char *what) {
    if (!__atomic_exchange_n(&sh->failed, 1, __ATOMIC_SEQ_CST))
        snprintf(sh->error, sizeof sh->error, "%s errno=%d", what, errno);
    __atomic_store_n(&sh->stop, 1, __ATOMIC_SEQ_CST);
}

static void max_into(long *m, long v) {
    long cur = __atomic_load_n(m, __ATOMIC_RELAXED);
    while (v > cur && !__atomic_compare_exchange_n(m, &cur, v, 0, __ATOMIC_RELAXED, __ATOMIC_RELAXED)) {
    }
}

/* One timed step of a writer: counts it and keeps the longest. */
#define STEP(expr, what)                                                                                               \
    do {                                                                                                               \
        long t0_ = now_ns();                                                                                           \
        if ((expr) < 0) {                                                                                              \
            fail(what);                                                                                                \
            return NULL;                                                                                               \
        }                                                                                                              \
        max_into(&sh->max_call_ns, now_ns() - t0_);                                                                    \
        __atomic_add_fetch(&sh->writer_ops, 1, __ATOMIC_RELAXED);                                                      \
    } while (0)

/* Waits for this chunk's turn at `rate_bps` across all writers; a writer that fell behind by more than a second
 * does not catch up in a burst. */
static void pace(long bytes) {
    long cost = bytes * 1000000000L / rate_bps;
    long now = now_ns();
    long slot = __atomic_fetch_add(&next_ns, cost, __ATOMIC_RELAXED);
    if (slot < now - 1000000000L) {
        __atomic_store_n(&next_ns, now + cost, __ATOMIC_RELAXED);
        return;
    }
    if (slot > now) {
        struct timespec d = {(slot - now) / 1000000000L, (slot - now) % 1000000000L};
        nanosleep(&d, NULL);
    }
}

/* A decimal argument; -1 if it is not one (atol maps to a glibc-only symbol with the host's headers). */
static long num(const char *s) {
    long v = 0;
    if (!*s)
        return -1;
    for (; *s; s++) {
        if (*s < '0' || *s > '9' || v > 100000000L)
            return -1;
        v = v * 10 + (*s - '0');
    }
    return v;
}

static unsigned rnd(unsigned *s) {
    *s = *s * 1103515245u + 12345u;
    return *s >> 8;
}

static void *writer(void *arg) {
    long id = (long)arg;
    unsigned seed = 0x9e3779b9u * (unsigned)(id + 1);
    char tmp[256], fin[256], old[256];
    char *buf = malloc(CHUNK);
    if (!buf) {
        fail("malloc");
        return NULL;
    }
    memset(buf, (int)id, CHUNK);
    for (long n = 0; !__atomic_load_n(&sh->stop, __ATOMIC_RELAXED); n++) {
        snprintf(tmp, sizeof tmp, "%s/stage/w%ld_%ld.tmp", dir, id, n);
        snprintf(fin, sizeof fin, "%s/stage/w%ld_%ld", dir, id, n % FINALS);
        int fd;
        STEP(fd = open(tmp, O_CREAT | O_WRONLY | O_TRUNC, 0644), "open O_CREAT");
        long len = (long)(rnd(&seed) % 16 + 1) * CHUNK; /* 64 KiB to 1 MiB, as a depot's chunks */
        for (long off = 0; off < len; off += CHUNK) {
            pace(CHUNK);
            STEP(write(fd, buf, CHUNK), "write");
            __atomic_add_fetch(&sh->bytes, CHUNK, __ATOMIC_RELAXED);
        }
        STEP(close(fd), "close");
        struct stat st;
        int existed = stat(fin, &st) == 0;
        STEP(rename(tmp, fin), "rename");
        __atomic_add_fetch(&sh->renames, 1, __ATOMIC_RELAXED);
        if (existed)
            __atomic_add_fetch(&sh->replaced, 1, __ATOMIC_RELAXED);
        struct timespec ts[2] = {{0, UTIME_NOW}, {0, UTIME_NOW}};
        STEP(utimensat(AT_FDCWD, fin, ts, 0), "utimensat");
        STEP(chmod(fin, 0644), "chmod");
        if (n % 4 == 3) {
            snprintf(old, sizeof old, "%s/stage/w%ld_%ld", dir, id, (n + FINALS / 2) % FINALS);
            if (unlink(old) == 0)
                __atomic_add_fetch(&sh->unlinks, 1, __ATOMIC_RELAXED);
            else if (errno != ENOENT) {
                fail("unlink");
                return NULL;
            }
        }
        /* The shared mapping (Steam's) and the heap's own mappings: faults and unmaps on the one address space. A
         * chunk of the cold fill file is read into fresh memory, so the kernel's copy fills its pages (frames taken
         * under the address space's lock while the cache is full) as a download reading back what it verifies. */
        for (int k = 0; k < 4; k++)
            map[(rnd(&seed) % (MAP_BYTES / 4096)) * 4096] = (char)n;
        __atomic_add_fetch(&sh->touches, 4, __ATOMIC_RELAXED);
        char *h = mmap(NULL, READ_BYTES, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (h == MAP_FAILED) {
            fail("mmap anon");
            return NULL;
        }
        long at = (long)(rnd(&seed) % (unsigned)(fill_mib > 1 ? fill_mib - 1 : 1)) << 20;
        STEP(pread(fill_fd, h, READ_BYTES, at), "pread fill.bin");
        STEP(munmap(h, READ_BYTES), "munmap");
    }
    free(buf);
    return NULL;
}

/* The "desktop": another process on the same file system. Each round is one call as a desktop program makes it
 * (create, write, stat, rename, remove a small file), timed and counted against the writers' steps meanwhile. */
static void desk(void) {
    char a[256], b[256], small[4096];
    memset(small, 'd', sizeof small);
    snprintf(a, sizeof a, "%s/desk/settings.tmp", dir);
    snprintf(b, sizeof b, "%s/desk/settings", dir);
    while (!__atomic_load_n(&sh->stop, __ATOMIC_RELAXED)) {
        long ops0 = __atomic_load_n(&sh->writer_ops, __ATOMIC_RELAXED);
        long t0 = now_ns();
        int fd = open(a, O_CREAT | O_WRONLY | O_TRUNC, 0644);
        struct stat st;
        if (fd < 0 || write(fd, small, sizeof small) != (long)sizeof small || close(fd) < 0 || stat(a, &st) < 0 ||
            rename(a, b) < 0 || unlink(b) < 0) {
            fail("desk call");
            return;
        }
        max_into(&sh->desk_max_ns, now_ns() - t0);
        max_into(&sh->desk_gap_ops, __atomic_load_n(&sh->writer_ops, __ATOMIC_RELAXED) - ops0);
        __atomic_add_fetch(&sh->desk_calls, 1, __ATOMIC_RELAXED);
        struct timespec d = {0, 20000000};
        nanosleep(&d, NULL);
    }
}

static int fill(long mib) {
    char p[256], *buf = malloc(1 << 20);
    if (!buf)
        return -1;
    memset(buf, 'f', 1 << 20);
    snprintf(p, sizeof p, "%s/fill.bin", dir);
    long t0 = now_ns();
    int fd = open(p, O_CREAT | O_WRONLY | O_TRUNC, 0644);
    if (fd < 0)
        return -1;
    for (long i = 0; i < mib; i++)
        if (write(fd, buf, 1 << 20) != 1 << 20)
            return -1;
    if (close(fd) < 0)
        return -1;
    printf("jam: fill mib=%ld ms=%ld\n", mib, (now_ns() - t0) / 1000000);
    fflush(stdout);
    free(buf);
    return 0;
}

int main(int argc, char **argv) {
    if (argc != 6) {
        fprintf(stderr, "usage: fs-jam <dir> <fill MiB> <jam seconds> <threads> <MB/s>\n");
        return 2;
    }
    dir = argv[1];
    fill_mib = num(argv[2]);
    long secs = num(argv[3]), threads = num(argv[4]), mbps = num(argv[5]);
    rate_bps = mbps * 1000000L;
    if (fill_mib < 0 || threads < 1 || threads > MAX_THREADS || secs < 1 || mbps < 1) {
        fprintf(stderr, "fs-jam: bad arguments\n");
        return 2;
    }
    sh = mmap(NULL, sizeof *sh, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    if (sh == MAP_FAILED) {
        perror("mmap shared");
        return 1;
    }
    char p[256];
    snprintf(p, sizeof p, "%s/stage", dir);
    if (mkdir(dir, 0755) < 0 && errno != EEXIST) {
        printf("jam: error mkdir errno=%d\n", errno);
        return 1;
    }
    if ((mkdir(p, 0755) < 0 && errno != EEXIST) || (snprintf(p, sizeof p, "%s/desk", dir), mkdir(p, 0755) < 0 && errno != EEXIST)) {
        printf("jam: error mkdir errno=%d\n", errno);
        return 1;
    }
    if (fill(fill_mib) < 0) {
        printf("jam: error fill errno=%d\n", errno);
        return 1;
    }
    snprintf(p, sizeof p, "%s/fill.bin", dir);
    if ((fill_fd = open(p, O_RDONLY)) < 0) {
        printf("jam: error fill.bin errno=%d\n", errno);
        return 1;
    }
    snprintf(p, sizeof p, "%s/map.bin", dir);
    int mfd = open(p, O_CREAT | O_RDWR | O_TRUNC, 0644);
    if (mfd < 0 || ftruncate(mfd, MAP_BYTES) < 0 || (map = mmap(NULL, MAP_BYTES, PROT_READ | PROT_WRITE, MAP_SHARED, mfd, 0)) == MAP_FAILED) {
        printf("jam: error map.bin errno=%d\n", errno);
        return 1;
    }
    pid_t d = fork();
    if (d < 0) {
        printf("jam: error fork errno=%d\n", errno);
        return 1;
    }
    if (d == 0) {
        desk();
        _exit(0);
    }
    next_ns = now_ns();
    long t0 = now_ns();
    pthread_t t[MAX_THREADS];
    long started = 0;
    for (; started < threads; started++)
        if (pthread_create(&t[started], NULL, writer, (void *)started) != 0) {
            fail("pthread_create");
            break;
        }
    while (!__atomic_load_n(&sh->stop, __ATOMIC_RELAXED) && now_ns() - t0 < secs * 1000000000L) {
        struct timespec s = {0, 100000000};
        nanosleep(&s, NULL);
    }
    __atomic_store_n(&sh->stop, 1, __ATOMIC_SEQ_CST);
    for (long i = 0; i < started; i++)
        pthread_join(t[i], NULL);
    int status = 0;
    if (waitpid(d, &status, 0) < 0 || !WIFEXITED(status) || WEXITSTATUS(status) != 0)
        fail("desk process");
    long ms = (now_ns() - t0) / 1000000;
    printf("jam: writers threads=%ld ms=%ld ops=%ld bytes=%ld renames=%ld replaced=%ld unlinks=%ld touches=%ld max_call_us=%ld\n", started,
           ms, sh->writer_ops, sh->bytes, sh->renames, sh->replaced, sh->unlinks, sh->touches, sh->max_call_ns / 1000);
    printf("jam: desk calls=%ld max_us=%ld gap_ops=%ld\n", sh->desk_calls, sh->desk_max_ns / 1000, sh->desk_gap_ops);
    if (sh->failed) {
        printf("jam: error %s\n", sh->error);
        return 1;
    }
    return 0;
}

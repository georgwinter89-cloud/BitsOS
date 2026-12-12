/* W53 AS: address space layout randomization for programs, as an ordinary user. The program execs itself
 * (/proc/self/exe) a few times and compares where the new image got its stack, its first mmap, its own code
 * (a static-PIE: placed by mmap), its break, the vDSO and AT_RANDOM's bytes: different with the default
 * layout, the same after personality(ADDR_NO_RANDOMIZE) (what `setarch -R` does before its exec), except
 * AT_RANDOM. Then SAMPLES starts measure the ranges Linux draws from (28 mmap bits, 16 GiB of stack, the
 * 8 KiB shift kept 16-aligned, 1 GiB of break): every value inside, and spread over more than half of it, which
 * 64 uniform draws miss with odds near 2^-58. Only relations are printed. Also the knobs: randomize_va_space reads 2 and a user may not write
 * it, mmap_rnd_bits is root's alone (0600). */
#include "abi.h"
#include <fcntl.h>
#include <stddef.h>
#include <sys/auxv.h>
#include <sys/mman.h>
#include <sys/personality.h>
#include <sys/wait.h>

#define RUNS 4
#define SAMPLES 64
#define GIB (1ul << 30)
/* DEFAULT_MAP_WINDOW less a page (the top user page), and PAGE_ALIGN(ELF_ET_DYN_BASE). */
#define TOP 0x7ffffffff000ul
#define DYN_BRK 0x555555555000ul

struct where {
    uint64_t stack, mmap, code, brk, vdso, argv;
    unsigned char random[16];
};

/* The child: reports its layout into fd `out`. */
static int report(int out, char **argv) {
    int local = 0;
    struct where w;
    memset(&w, 0, sizeof w);
    w.stack = (uint64_t)&local;
    void *m = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    w.mmap = m == MAP_FAILED ? 0 : (uint64_t)m;
    w.code = (uint64_t)&report;
    w.brk = (uint64_t)sbrk(0);
    w.vdso = getauxval(AT_SYSINFO_EHDR);
    /* The C start passes the entry rsp plus 8 (past argc). */
    w.argv = (uint64_t)argv;
    memcpy(w.random, (void *)getauxval(AT_RANDOM), 16);
    return write(out, &w, sizeof w) == sizeof w ? 0 : 1;
}

/* Runs one child with `pers` set before its exec and reads its report. */
static int one(unsigned long pers, struct where *w) {
    int p[2];
    if (pipe(p) != 0)
        return -1;
    pid_t c = fork();
    if (c == 0) {
        close(p[0]);
        if (personality(pers) == -1)
            _exit(3);
        char fd[16];
        snprintf(fd, sizeof fd, "%d", p[1]);
        char *argv[] = {"abi-aslr", "report", fd, NULL};
        char *envp[] = {"PATH=/bin", "HOME=/", "ABI_TEST=1", NULL};
        execve("/proc/self/exe", argv, envp);
        _exit(4);
    }
    close(p[1]);
    ssize_t n = read(p[0], w, sizeof *w);
    close(p[0]);
    int st = 0;
    waitpid(c, &st, 0);
    return n == (ssize_t)sizeof *w && WIFEXITED(st) && WEXITSTATUS(st) == 0 ? 0 : -1;
}

/* How many of the RUNS values of field `f` are pairwise different. */
#define ALL_DIFFER(ws, f) all_differ_at(ws, offsetof(struct where, f))
static int all_differ_at(struct where *ws, size_t off) {
    for (int i = 0; i < RUNS; i++)
        for (int j = i + 1; j < RUNS; j++)
            if (*(uint64_t *)((char *)&ws[i] + off) == *(uint64_t *)((char *)&ws[j] + off))
                return 0;
    return 1;
}
#define ALL_SAME(ws, f) all_same_at(ws, offsetof(struct where, f))
static int all_same_at(struct where *ws, size_t off) {
    for (int i = 1; i < RUNS; i++)
        if (*(uint64_t *)((char *)&ws[i] + off) != *(uint64_t *)((char *)&ws[0] + off))
            return 0;
    return 1;
}
static int randoms_differ(struct where *ws) {
    for (int i = 1; i < RUNS; i++)
        if (memcmp(ws[i].random, ws[0].random, 16) == 0)
            return 0;
    return 1;
}

static void layouts(const char *what, unsigned long pers) {
    struct where ws[RUNS];
    for (int i = 0; i < RUNS; i++) {
        if (one(pers, &ws[i]) != 0) {
            printf("%s: child %d failed\n", what, i);
            return;
        }
    }
    int fixed = pers & ADDR_NO_RANDOMIZE;
    char l[128];
    const char *rel = fixed ? "the same" : "all different";
#define REL(name, f)                                                         \
    snprintf(l, sizeof l, "%s: " name " %s", what, rel);                     \
    yes(l, fixed ? ALL_SAME(ws, f) : ALL_DIFFER(ws, f));
    REL("stack", stack);
    REL("mmap", mmap);
    REL("program", code);
    REL("break", brk);
    REL("vdso", vdso);
    snprintf(l, sizeof l, "%s: AT_RANDOM all different", what);
    yes(l, randoms_differ(ws));
    snprintf(l, sizeof l, "%s: vdso below the stack, the break below the program", what);
    yes(l, ws[0].vdso < ws[0].stack && ws[0].brk < ws[0].code);
    if (fixed) {
        /* Linux's fixed layout (setarch -R): the stack in the last 8 MiB, mmap below 0x7ffff7fff000. */
        snprintf(l, sizeof l, "%s: stack in the top 8 MiB, mmap below 0x7ffff7fff000", what);
        yes(l, ws[0].stack > 0x7ffffffff000ul - (8ul << 20) && ws[0].mmap < 0x7ffff7fff000ul && ws[0].code < 0x7ffff7fff000ul);
        /* A static-PIE's break starts at PAGE_ALIGN(ELF_ET_DYN_BASE); the C library's start may have moved it a little. */
        snprintf(l, sizeof l, "%s: the break of a static-PIE in the first MiB from 0x555555555000", what);
        yes(l, ws[0].brk >= 0x555555555000ul && ws[0].brk < 0x555555555000ul + (1ul << 20));
    }
}

/* The lowest and highest of field `f` over n reports. */
#define SPAN(ws, n, f, lo, hi)                    \
    do {                                          \
        lo = hi = ws[0].f;                        \
        for (int i_ = 1; i_ < n; i_++) {          \
            lo = ws[i_].f < lo ? ws[i_].f : lo;   \
            hi = ws[i_].f > hi ? ws[i_].f : hi;   \
        }                                         \
    } while (0)

static void ranges(void) {
    static struct where ws[SAMPLES];
    for (int i = 0; i < SAMPLES; i++) {
        if (one(0, &ws[i]) != 0) {
            printf("ranges: child %d failed\n", i);
            return;
        }
    }
    uint64_t lo, hi, mlo, mhi;
    /* The stack's end: up to 16 GiB (STACK_RND_MASK) below the top, a local of main a few KiB under it. */
    SPAN(ws, SAMPLES, stack, lo, hi);
    yes("ranges: every stack within 16 GiB + 64 KiB below the top", hi < TOP && lo > TOP - 16 * GIB - (64ul << 10));
    yes("ranges: the stacks spread over more than 8 GiB", hi - lo > 8 * GIB);
    int aligned = 1, shifted = 0;
    for (int i = 0; i < SAMPLES; i++) {
        aligned &= ws[i].argv % 16 == 8;
        shifted |= (ws[i].argv & 0xfff) != (ws[0].argv & 0xfff);
    }
    yes("ranges: rsp 16-aligned at every entry", aligned);
    yes("ranges: the stack's place in its page not always the same", shifted);
    /* The first mmap sits a fixed distance below the mmap base (the image, the vDSO): it spreads as the base. */
    SPAN(ws, SAMPLES, mmap, mlo, mhi);
    yes("ranges: the mmaps spread over at most 1 TiB + 1 GiB", mhi - mlo <= 1024 * GIB + GIB);
    yes("ranges: the mmaps spread over more than 512 GiB", mhi - mlo > 512 * GIB);
    yes("ranges: every mmap at least 16 GiB below the top, below every stack", mhi < TOP - 16 * GIB && mhi < lo);
    /* A static-PIE's break: PAGE_ALIGN(ELF_ET_DYN_BASE) plus up to 1 GiB, which the C start may move a little. */
    SPAN(ws, SAMPLES, brk, lo, hi);
    yes("ranges: every break within 1 GiB + 1 MiB above 0x555555555000", lo >= DYN_BRK && hi < DYN_BRK + GIB + (1ul << 20));
    yes("ranges: the breaks spread over more than 512 MiB", hi - lo > GIB / 2);
}

static void knobs(void) {
    char b[32] = {0};
    int fd = open("/proc/sys/kernel/randomize_va_space", O_RDONLY);
    ssize_t n = fd >= 0 ? read(fd, b, sizeof b - 1) : -1;
    printf("randomize_va_space %s", n > 0 ? b : "unreadable\n");
    if (fd >= 0)
        close(fd);
    errno = 0;
    fd = open("/proc/sys/kernel/randomize_va_space", O_WRONLY);
    printf("randomize_va_space open for writing as a user = %s\n", fd >= 0 ? "ok" : ename(errno));
    if (fd >= 0)
        close(fd);
    errno = 0;
    fd = open("/proc/sys/vm/mmap_rnd_bits", O_RDONLY);
    printf("mmap_rnd_bits open as a user = %s\n", fd >= 0 ? "ok" : ename(errno));
    if (fd >= 0)
        close(fd);
    SYS("personality(read)", SYS_personality, 0xffffffffl);
}

int main(int argc, char **argv) {
    if (argc == 3 && strcmp(argv[1], "report") == 0)
        return report(atoi(argv[2]), argv);
    if (getuid() == 0) {
        puts("run this as an ordinary user");
        return 2;
    }
    knobs();
    layouts("default", 0);
    ranges();
    layouts("ADDR_NO_RANDOMIZE", ADDR_NO_RANDOMIZE);
    long back = personality(0xffffffff);
    yes("the caller's own personality unchanged", back == 0);
    puts("abi aslr: done");
    return 0;
}

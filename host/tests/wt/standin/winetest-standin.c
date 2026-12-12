/* WT: a stand-in for winetest.exe, built here with mingw-w64, so the comparison's runners (cachyos.sh, v2.sh) can run
 * end to end before WineHQ's winetest is downloaded. It takes the arguments the runners give winetest
 * (-c -t TAG -o FILE, then module, module:unit or -m MAIL), refuses the whole set without a contact address as
 * winetest does (programs/winetest/main.c of Wine 11.22), and writes its report in winetest's format (the lines
 * wt_rows.py reads): each unit runs as a child process of its own, as in winetest, and ends with "done (<exit code>)".
 * Its units: pass (files in %TEMP%), fail (one failure), crash (an access violation in the child), sock (a TCP
 * connection over 127.0.0.1); hang (never ends) runs only when named, so a runner's stop can be seen. It is no
 * conformance test: it only drives the runners' plumbing through the real Wine. */
#include <winsock2.h>
#include <windows.h>
#include <stdio.h>
#include <string.h>

static const char *UNITS[] = {"pass", "fail", "crash", "sock"};
#define NUNITS (sizeof(UNITS) / sizeof(UNITS[0]))
static int ok_count, failures;

#define ok(c, ...) do { ok_count++; if (!(c)) { failures++; printf("standin.c:%d: Test failed: ", __LINE__); printf(__VA_ARGS__); printf("\n"); } } while (0)

static int finish(const char *unit)
{
    printf("%04lx:%s: %d tests executed (0 marked as todo, 0 as flaky, %d failures), 0 skipped.\n", GetCurrentProcessId(), unit, ok_count,
           failures);
    fflush(stdout);
    return failures > 255 ? 255 : failures;
}

static int unit_pass(void)
{
    char dir[MAX_PATH], path[MAX_PATH], buf[16] = {0};
    DWORD n = 0;
    ok(GetTempPathA(sizeof(dir), dir) > 0, "GetTempPath failed %lu", GetLastError());
    ok(GetTempFileNameA(dir, "wt", 0, path) != 0, "GetTempFileName failed %lu", GetLastError());
    HANDLE h = CreateFileA(path, GENERIC_READ | GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, FILE_FLAG_DELETE_ON_CLOSE, NULL);
    ok(h != INVALID_HANDLE_VALUE, "CreateFile failed %lu", GetLastError());
    ok(WriteFile(h, "winetest", 8, &n, NULL) && n == 8, "WriteFile wrote %lu", n);
    SetFilePointer(h, 0, NULL, FILE_BEGIN);
    ok(ReadFile(h, buf, 8, &n, NULL) && n == 8 && !memcmp(buf, "winetest", 8), "ReadFile read %lu: %s", n, buf);
    CloseHandle(h);
    ok(GetFileAttributesA(path) == INVALID_FILE_ATTRIBUTES, "the file is still there after close");
    return finish("pass");
}

static int unit_fail(void)
{
    ok(1 + 1 == 2, "arithmetic");
    ok(0, "this unit fails on purpose (the stand-in's failed verdict)");
    return finish("fail");
}

static int unit_crash(void)
{
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    ok(1, "before the crash");
    fflush(stdout);
    *(volatile int *)0 = 1;
    return finish("crash");
}

static int unit_sock(void)
{
    WSADATA w;
    struct sockaddr_in a = {0};
    int len = sizeof(a);
    char got[8] = {0};
    ok(WSAStartup(MAKEWORD(2, 2), &w) == 0, "WSAStartup failed");
    SOCKET l = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP), c = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    ok(l != INVALID_SOCKET && c != INVALID_SOCKET, "socket failed %d", WSAGetLastError());
    a.sin_family = AF_INET;
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    ok(bind(l, (struct sockaddr *)&a, sizeof(a)) == 0, "bind failed %d", WSAGetLastError());
    ok(getsockname(l, (struct sockaddr *)&a, &len) == 0, "getsockname failed %d", WSAGetLastError());
    ok(listen(l, 1) == 0, "listen failed %d", WSAGetLastError());
    ok(connect(c, (struct sockaddr *)&a, sizeof(a)) == 0, "connect failed %d", WSAGetLastError());
    SOCKET s = accept(l, NULL, NULL);
    ok(s != INVALID_SOCKET, "accept failed %d", WSAGetLastError());
    ok(send(c, "wt", 2, 0) == 2, "send failed %d", WSAGetLastError());
    ok(recv(s, got, sizeof(got), 0) == 2 && !memcmp(got, "wt", 2), "recv got %s", got);
    closesocket(s);
    closesocket(c);
    closesocket(l);
    WSACleanup();
    return finish("sock");
}

static int unit_hang(void)
{
    ok(1, "before the wait");
    fflush(stdout);
    Sleep(INFINITE);
    return finish("hang");
}

/* One unit in a child of its own; its output into the report; winetest's done line with the child's exit code. */
static void run_unit(FILE *rep, const char *self, const char *unit)
{
    char cmd[2 * MAX_PATH], buf[4096];
    SECURITY_ATTRIBUTES sa = {sizeof(sa), NULL, TRUE};
    HANDLE rd, wr;
    STARTUPINFOA si;
    PROCESS_INFORMATION pi;
    DWORD n, code = 0, t0 = GetTickCount();
    fprintf(rep, "standin:%s start host/tests/wt/standin/winetest-standin.c\n", unit);
    fflush(rep);
    CreatePipe(&rd, &wr, &sa, 0);
    SetHandleInformation(rd, HANDLE_FLAG_INHERIT, 0);
    ZeroMemory(&si, sizeof(si));
    si.cb = sizeof(si);
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdOutput = si.hStdError = wr;
    si.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
    snprintf(cmd, sizeof(cmd), "\"%s\" --unit %s", self, unit);
    if (!CreateProcessA(NULL, cmd, NULL, NULL, TRUE, 0, NULL, NULL, &si, &pi)) {
        fprintf(rep, "standin: CreateProcess failed %lu\n", GetLastError());
        CloseHandle(rd);
        CloseHandle(wr);
        return;
    }
    CloseHandle(wr);
    while (ReadFile(rd, buf, sizeof(buf), &n, NULL) && n)
        fwrite(buf, 1, n, rep);
    WaitForSingleObject(pi.hProcess, INFINITE);
    GetExitCodeProcess(pi.hProcess, &code);
    fprintf(rep, "standin:%s:%04lx done (%ld) in %lus 0B\n", unit, pi.dwProcessId, (long)code, (GetTickCount() - t0) / 1000);
    fflush(rep);
    CloseHandle(pi.hProcess);
    CloseHandle(pi.hThread);
    CloseHandle(rd);
}

int main(int argc, char **argv)
{
    const char *tag = "-", *out = NULL, *test = NULL, *mail = NULL;
    char self[MAX_PATH];
    if (argc == 3 && !strcmp(argv[1], "--unit")) {
        if (!strcmp(argv[2], "pass")) return unit_pass();
        if (!strcmp(argv[2], "fail")) return unit_fail();
        if (!strcmp(argv[2], "crash")) return unit_crash();
        if (!strcmp(argv[2], "sock")) return unit_sock();
        if (!strcmp(argv[2], "hang")) return unit_hang();
        return 2;
    }
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "-c")) continue;
        if (!strcmp(argv[i], "-t") && i + 1 < argc) tag = argv[++i];
        else if (!strcmp(argv[i], "-o") && i + 1 < argc) out = argv[++i];
        else if (!strcmp(argv[i], "-m") && i + 1 < argc) mail = argv[++i];
        else if (argv[i][0] != '-') test = argv[i];
        else { fprintf(stderr, "winetest-standin: unknown option %s\n", argv[i]); return 2; }
    }
    if (!out) { fprintf(stderr, "winetest-standin: -o FILE is needed (it submits nothing)\n"); return 2; }
    if (!test && !mail) {
        fprintf(stderr, "Fatal error: Please specify an email address (-m option) to enable developers\n");
        return 1;
    }
    FILE *rep = fopen(out, "w");
    if (!rep) { fprintf(stderr, "winetest-standin: cannot write %s\n", out); return 1; }
    GetModuleFileNameA(NULL, self, sizeof(self));
    fprintf(rep, "Version 4\nTests from build standin\nTag: %s\nTest output:\n", tag);
    for (size_t u = 0; u < NUNITS; u++) {
        char name[64];
        snprintf(name, sizeof(name), "standin:%s", UNITS[u]);
        if (test && strcmp(test, "standin") && strcmp(test, name)) continue;
        run_unit(rep, self, UNITS[u]);
    }
    if (test && !strcmp(test, "standin:hang")) run_unit(rep, self, "hang");
    fclose(rep);
    return 0;
}

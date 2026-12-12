#!/usr/bin/env python3
"""TS-1: ktests.py against a stand-in for the Mini-PC's MCP (TLS on 127.0.0.1 with keys of its own, as the real
service speaks it since wave 65): the judgement,
the record file, and above all the machine put back after a red run. WZ: user_start.py (user-start.sh's checker, and
QEMU's ab/40-user-start) against a stand-in that answers as uid 1000, or not; data_move.py's comparison of the two
trees; commit_time.py's and reboot_quiet.py's verdicts and refusals. A step of `cargo xtask test`; nothing
here touches a machine. Usage: selftest.py <scratch dir>"""
import base64
import contextlib
import io
import json
import os
import ssl
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "..", "ab"))
import commit_time  # noqa: E402
import data_move  # noqa: E402
import ktests  # noqa: E402
import reboot_quiet  # noqa: E402
import user_start  # noqa: E402

TOKEN = "selftest-token"
PROBE = ktests.BARE_PROBE
WHOLE = """call 1 ktest: finished after 1.0 s
ktest "": passed=2 failed=0 skipped=2 refused=1 (hardware: skip = belongs to another run)
ok a.b (1 ms)
ok dp.c (1 ms)
skip e.f: belongs to a QEMU run
skip nv.g: belongs to a QEMU run
refused i.j: Audible: makes sound; not over MCP on hardware (R8e)
"""


class Machine:
    """What the scripts can see of the Mini-PC. The switches make it misbehave."""

    def __init__(self, **switches):
        self.desktop = True
        self.level = "warn,net=debug"
        self.config = "token=x\n"
        self.calls = []
        self.during_ktest = None  # the level and the desktop while the long run was going
        self.get_fails = self.set_back_fails = self.keys_refused = self.quit_ignored = self.stays_open = False
        self.back_on_keys = True
        self.__dict__.update(switches)

    def tool(self, name, a):
        self.calls.append((name, a))
        if name == "list_dir":
            return self.list_dir(a["path"])
        if name == "read_file":
            data = {
                "/proc/105/comm": b"bitscomp\n",
                "/proc/105/status": b"Name:\tbitscomp\nState:\tS (sleeping)\n",
                "/proc/7/comm": b"oldholder\n",
                "/proc/7/status": b"Name:\toldholder\nState:\tS (sleeping)\n",
                "/proc/9/comm": b"undead\n",
                "/proc/9/status": b"Name:\tundead\nState:\tZ (zombie)\n",
            }.get(a["path"], self.config.encode())
            off = a.get("offset", 0)
            part = data[off:]
            return False, json.dumps({"data": base64.b64encode(part).decode(), "length": len(part), "eof": True})
        if name == "settings_get":
            return (True, "settingsd does not answer") if self.get_fails else (False, json.dumps({"key": a["key"], "value": self.level}))
        if name == "settings_set":
            if self.set_back_fails and a["value"] != ktests.TEST_LEVEL:
                return True, "the guard says no"
            self.level = a["value"]
            return False, json.dumps({"new": a["value"]})
        if name == "send_keys":
            if self.keys_refused:
                return True, "refused"
            if self.back_on_keys:
                self.desktop = True
            return False, "sent"
        if name == "run":
            return self.shell(a["args"][1])
        if name == "ktest":
            return self.ktest(a["filter"])
        raise ValueError(f"no such tool in the stand-in: {name}")

    def list_dir(self, path):
        if path == "/proc":
            pids = ["1", "9"] + (["105"] if self.desktop else []) + (["7"] if self.stays_open else [])
            lines = [f"dr-xr-xr-x     0:0                0 {p}/" for p in pids]
            return False, "\n".join(["/proc: x entries (proc)", "lrwxrwxrwx     0:0                0 self -> 1"] + lines) + "\n"
        target = {"/proc/105/fd": "/dev/fb0", "/proc/7/fd": "/dev/input/event0"}.get(path)
        line = f"lrwx------     0:0                0 3 -> {target}" if target else "lrwx------     0:0                0 3 -> /dev/null"
        return False, f"{path}: 1 entries (proc)\n{line}\n"

    def ktest(self, flt):
        if flt == PROBE:
            line = f"skip {PROBE}: belongs to the Mini-PC run without the desktop: a program holds the screen" if self.desktop else f"ok {PROBE} (1 ms)"
            return False, f"call 1 ktest: finished\n{line}\n"
        self.during_ktest = (self.level, self.desktop)
        return False, WHOLE

    def shell(self, cmd):
        if cmd == "exec bitscomp ctl quit":
            if not self.quit_ignored:
                self.desktop = False
            return False, "ok\n"
        return False, "\n"

    def used(self, tool):
        return [a for n, a in self.calls if n == tool]


_KEYS = []


def _keys():
    """A server key and a client store for the stand-in, made once per process with the QEMU images' key maker
    (host/tests/lib/mcp-test-keys.mjs); the scripts find the store as --tls auto does (BITSOS_MCP_STORE)."""
    if not _KEYS:
        d = os.path.join(tempfile.mkdtemp(prefix="minipc-selftest-"), "keys")
        subprocess.run(["node", os.path.join(HERE, "..", "lib", "mcp-test-keys.mjs"), d], check=True, capture_output=True)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.minimum_version = ssl.TLSVersion.TLSv1_3
        ctx.load_cert_chain(os.path.join(d, "standin", "server.crt.pem"), os.path.join(d, "standin", "server.key.pem"))
        os.environ["BITSOS_MCP_STORE"] = d
        _KEYS.append(ctx)
    return _KEYS[0]


def serve(machine):
    class H(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            assert self.headers["Authorization"] == f"Bearer {TOKEN}"
            p = body["params"]
            err, text = machine.tool(p["name"], p["arguments"])
            content = [{"type": "text", "text": text}]
            if p["name"] == "screen":
                content.append({"type": "image", "data": base64.b64encode(b"PNG").decode()})
            out = json.dumps({"jsonrpc": "2.0", "id": 1, "result": {"content": content, "isError": err}}).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(out)))
            self.end_headers()
            self.wfile.write(out)

    srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
    srv.socket = _keys().wrap_socket(srv.socket, server_side=True)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


def run_ktests(machine, run, out):
    """ktests.py's main in this process -> (exit text or None for green, what it printed)."""
    srv = serve(machine)
    argv, printed = sys.argv, io.StringIO()
    sys.argv = ["ktests.py", run, f"127.0.0.1:{srv.server_address[1]}", "--out", out]
    code = None
    try:
        with contextlib.redirect_stdout(printed):
            ktests.main()
    except SystemExit as e:
        code = str(e.code)
    finally:
        sys.argv = argv
        srv.shutdown()
    return code, printed.getvalue()


def check(cond, what, detail=""):
    if not cond:
        raise SystemExit(f"RED: {what}\n{detail}")
    print(f"ok: {what}", flush=True)


def judge_and_record():
    text = """ktest "": passed=1 failed=1 skipped=2 refused=1 (hardware: skip = belongs to another run)
ok a.b (1 ms)
FAIL c.d: no device
skip e.f: belongs to a QEMU run
skip g.h: belongs to the Mini-PC run without the desktop: a program holds the screen
refused i.j: Audible: makes sound; not over MCP on hardware (R8e)
"""
    r = ktests.parse(text)
    check([n for n, _ in r["ok"]] == ["a.b"] and [n for n, _ in r["FAIL"]] == ["c.d"], "the answer's lines are read")
    check(ktests.judge("desktop", r) == ["FAIL c.d: no device"], "desktop: a Screen test of the other run is no problem")
    check(any("still held" in b for b in ktests.judge("bare", r)), "bare: the same line is red")
    r = ktests.parse("skip k.l: no device\nrefused m.n: something else\n")
    check(len(ktests.judge("desktop", r)) == 2, "a test skipping itself and an unknown refusal are red")
    ktests.RAN, ran = tempfile.mktemp(), ktests.RAN
    try:
        with contextlib.redirect_stdout(io.StringIO()):
            ktests.record("desktop", ["a.b", "c.d"], "85")
            ktests.record("desktop", ["a.b"], "86")
        with open(ktests.RAN) as f:
            lines = f.read().split("\n")
        check([l.split()[0] for l in lines if l] == ["c.d", "a.b"] and lines[1].endswith(" 86"), "a test recorded again keeps one line", lines)
    finally:
        os.unlink(ktests.RAN)
        ktests.RAN = ran


def machine_put_back(out):
    old = "warn,net=debug"
    m = Machine()
    code, text = run_ktests(m, "desktop", out)
    check(code is None and "GREEN" in text, "desktop run green", text)
    check(m.during_ktest == (ktests.TEST_LEVEL, True) and m.level == old, "desktop: info during the run, the machine's own value afterwards, also without a line in CONFIG.TXT", text)
    check(not [a for a in m.used("run") if "ctl quit" in a["args"][1]] and not m.used("send_keys"), "desktop: the desktop is left alone")
    with open(os.path.join(out, "ktest-desktop.txt")) as f:
        check("ok a.b" in f.read(), "the whole answer is in the file")

    m = Machine()
    code, text = run_ktests(m, "bare", out)
    check(code is None and "GREEN" in text, "bare run green", text)
    check(m.during_ktest == (ktests.TEST_LEVEL, False), "bare: the long run sees no desktop", text)
    check(m.desktop and m.level == old and len(m.used("send_keys")) == 1, "bare: desktop and level are back", text)

    m = Machine(keys_refused=True)
    code, text = run_ktests(m, "bare", out)
    check(code and "RED" in code and "send_keys refused" in text and m.level == old, "bare: send_keys refused is RED, not a warning; the level still goes back", text)
    check("ok a.b" in open(os.path.join(out, "ktest-bare.txt")).read(), "and the results are kept")

    m = Machine(back_on_keys=False)
    code, text = run_ktests(m, "bare", out)
    check(code and "did not come back" in text and m.level == old, "bare: a desktop that does not come back is RED", text)

    m = Machine(quit_ignored=True)
    code, text = run_ktests(m, "bare", out)
    check(code and "still holds the screen" in code and m.during_ktest is None, "bare: a desktop that will not quit is RED, the run does not start", text)
    check(not m.used("send_keys") and m.level == old, "bare: and nothing is typed into it; the level goes back", text)

    m = Machine(stays_open=True)
    code, text = run_ktests(m, "bare", out)
    check(code and "oldholder" in code and m.during_ktest is None, "bare: a process left holding the devices is RED, by name", text)
    check(m.desktop and m.level == old, "bare: the desktop is started again all the same", text)

    m = Machine(set_back_fails=True)
    code, text = run_ktests(m, "bare", out)
    check(code and "the log level" in text and m.desktop, "the level refused at the end: RED, the desktop is back", text)
    check("ok a.b" in open(os.path.join(out, "ktest-bare.txt")).read(), "and the results are kept")

    m = Machine(get_fails=True, config="loglevel=warn\n")
    code, text = run_ktests(m, "desktop", out)
    check(code is None and "WARNING" in text and m.level == "warn", "no settings_get: CONFIG.TXT's level, with a warning", text)
    m = Machine(get_fails=True)
    code, text = run_ktests(m, "desktop", out)
    check(code is None and m.level == ktests.NORMAL_LEVEL, "no settings_get and no line: the normal level", text)

    m = Machine(desktop=False)
    code, text = run_ktests(m, "bare", out)
    check(code is None and not m.used("send_keys") and not m.desktop, "bare in a boot without the desktop: nothing is stopped, nothing started", text)
    check(not [a for a in m.used("run") if "ctl quit" in a["args"][1]], "and no quit goes out")

    for f in ktests.FORBIDDEN:
        m = Machine(config=f + "\n")
        code, text = run_ktests(m, "bare", out)
        check(code and f in code and not m.used("settings_set") and not m.used("ktest"), f"a CONFIG with {f} stops the script before it changes anything", text)


def answer(code, out="", err="", signal=None):
    """The run tool's answer."""
    end = f"signal {signal} (SIGKILL), code {128 + signal}" if signal else f"exit {code}"
    o, e = out.encode(), err.encode()
    return f"pid 7 ended: {end}\n--- stdout ({len(o)} bytes) ---\n{out}\n--- stderr ({len(e)} bytes) ---\n{err}\n"


class UserMachine:
    """The machine user_start.py sees: `id` and the table's programs. `uid` and `progs` (argv -> answer) make it
    misbehave."""

    def __init__(self, uid="1000", progs=None, data=("mounted pool rw\n",)):
        self.uid, self.progs, self.calls = uid, progs or {}, []
        self.data, self.data_reads = list(data), 0

    def tool(self, name, a):
        self.calls.append((name, a))
        if name == "version":
            return False, "BitsOS V2"
        if name != "run":
            raise ValueError(f"no such tool in the stand-in: {name}")
        argv = " ".join([a["path"], *a.get("args", [])])
        if argv == "id -u":
            return False, answer(0, self.uid + "\n")
        if argv == "id -G":
            return False, answer(0, "1000\n")
        if argv == "cat /run/bitsos/data-state":
            self.data_reads += 1
            return False, answer(0, self.data.pop(0) if len(self.data) > 1 else self.data[0])
        if argv not in self.progs:
            return True, f"{a['path']}: not found"
        return False, self.progs[argv]


TABLE = """# a comment
help   0 empty 10 tool --help
usage  2 some  10 tool --bogus
check  0 any   60 /bin/sh /x/check --check | user: runs as uid 1000 | none missing
serve  ready any 2 daemon serve | listening on
"""
GOOD = {
    "tool --help": answer(0, "usage: tool\n"),
    "tool --bogus": answer(2, "", "tool: unknown option --bogus\n"),
    "/bin/sh /x/check --check": answer(0, "x: user: runs as uid 1000\nx: libraries: 3 found, none missing\n", "note\n"),
    "daemon serve": answer(None, "listening on /run/x\n", signal=9),
}


def run_user_start(machine, table, out, extra=()):
    """user_start.py's main against `machine` -> (exit text or None for green, what it printed)."""
    path = os.path.join(out, "uid-table.txt")
    with open(path, "w") as f:
        f.write(table)
    srv = serve(machine)
    printed, code = io.StringIO(), None
    try:
        with contextlib.redirect_stdout(printed):
            user_start.main([f"127.0.0.1:{srv.server_address[1]}", path, *extra])
    except SystemExit as e:
        code = str(e.code)
    finally:
        srv.shutdown()
    return code, printed.getvalue()


def user_start_cases(out):
    m = UserMachine(progs=dict(GOOD))
    code, text = run_user_start(m, TABLE, out, ["--wait", "5"])
    check(code is None and "GREEN: 4 programs" in text, "user_start: the table green on a machine that answers as it says", text)
    serve_call = [a for n, a in m.calls if n == "run" and a["path"] == "daemon"][0]
    check(serve_call.get("kill_after_ms") == 2000 and serve_call["timeout_ms"] > 2000, "user_start: a ready case is ended after its seconds", serve_call)
    code, text = run_user_start(UserMachine(uid="0", progs=dict(GOOD)), TABLE, out)
    check(code and "not as the normal user 1000" in code, "user_start: a run tool that starts programs as root is RED before any case", text)
    bad = {
        "tool --help": (answer(1, "usage\n"), "exit 1, want exit 0"),
        "tool --bogus": (answer(2), "no text on stderr"),
        "/bin/sh /x/check --check": (answer(0, "x: user: runs as uid 1000\n", "mkdir /data/x: Permission denied\n"), "no 'none missing'"),
        "daemon serve": (answer(0, "listening on x\n"), "ended by itself"),
    }
    for argv, (ans, why) in bad.items():
        progs = dict(GOOD, **{argv: ans})
        code, text = run_user_start(UserMachine(progs=progs), TABLE, out)
        check(code and "1 of 4" in code and why in text, f"user_start: RED when {argv} says {why}", text)
    progs = dict(GOOD, **{"/bin/sh /x/check --check": answer(0, "x: user: runs as uid 1000 none missing\n", "mkdir /data/x: Permission denied\n")})
    code, text = run_user_start(UserMachine(progs=progs), TABLE, out)
    check(code and "stderr says 'Permission denied'" in text, "user_start: a refusal on stderr the table does not name is RED", text)
    m = UserMachine(progs=dict(GOOD), data=["waiting\n", "creating\n", "mounted pool rw created\n"])
    user_start.data_ready.__defaults__ = (300, 0.01)
    code, text = run_user_start(m, TABLE, out)
    check(code is None and m.data_reads == 3, "user_start: the cases wait while /data is still being made", text)
    m = UserMachine(progs=dict(GOOD), data=["waiting\n", "creating\n", "waiting\n", "mounted pool rw\n"])
    code, text = run_user_start(m, TABLE, out)
    check(code and "went back from 'creating' to 'waiting'" in code and "ok: help" not in text, "user_start: a /data state that goes back is RED before any case", text)
    for state, why in [("skipped no room on the stick for data.img\n", "skipped no room"), ("mounted pool ro\n", "mounted pool ro")]:
        code, text = run_user_start(UserMachine(progs=dict(GOOD), data=[state]), TABLE, out)
        check(code and why in code and "ok: help" not in text, f"user_start: a /data that says {why!r} is RED before any case", text)
    code, text = run_user_start(UserMachine(progs={}), TABLE, out)
    check(code and "4 of 4" in code and "run refused" in text, "user_start: a program the machine does not have is RED", text)
    for t, why in [("x 0 empty 10\n", "want <name>"), ("x 0 loud 10 p\n", "stderr"), ("x ready any 5 p\n", "ready line"), ("x 0 any 0 p\n", "seconds"), ("x 0 any 1 p\nx 0 any 1 q\n", "twice"), ("# none\n", "no case")]:
        try:
            user_start.parse_table(t)
            check(False, f"user_start: the table line {t!r} is refused")
        except ValueError as e:
            check(why in str(e), f"user_start: the table line {t!r} is refused ({why})", str(e))
    for table in ("user/tools/uid-cases.txt", "host/tests/minipc/uid-foreign.txt"):
        with open(os.path.join(HERE, "..", "..", "..", table)) as f:
            check(len(user_start.parse_table(f.read())) > 3, f"user_start: {table} reads")


def data_move_cases():
    """data_move.py's comparison of the stick's manifest with /data's (nv/42-window-setup, the Mini-PC's move)."""
    start = 1000
    file = lambda mtime, sha="aa", size="5": ({"mode": "81a4", "uid": "0", "gid": "0", "target": None, "size": size, "mtime": str(mtime), "sha": sha, "nlink": "1"}, "7")
    folder = lambda mtime: ({"mode": "41ed", "uid": "0", "gid": "0", "target": None, "mtime": str(mtime)}, "2")
    src = {".": folder(10), "ctx": folder(10), "ctx/FORMAT": file(10), "etc": folder(10), "etc/x": file(10)}

    def judged(changes):
        dst = dict(src, **changes)
        return data_move.compare(src, dst, start)

    check(judged({}) == ([], []), "data_move: the same trees: nothing differs")
    bad, live = judged({"ctx": folder(1005), "ctx/FORMAT": file(20)})
    check(not bad and any(x.startswith("ctx/FORMAT:") for x in live), "data_move: a file put in place again in a folder written after the start, only its time differs: a running service's", (bad, live))
    for what, f in [("content", file(20, sha="bb")), ("size", file(20, size="6"))]:
        bad, live = judged({"ctx": folder(1005), "ctx/FORMAT": f})
        check(bad and bad[0].startswith("ctx/FORMAT:") and not any(x.startswith("ctx/FORMAT:") for x in live),
              f"data_move: a file whose {what} differs is RED, also in a folder written after the start", (bad, live))
    bad, live = judged({"etc/x": file(20)})
    check(bad and bad[0].startswith("etc/x:") and not live, "data_move: a file whose time differs in a folder nobody wrote since the start is RED", (bad, live))
    bad, live = judged({"etc/x": file(1001, sha="bb")})
    check(not bad and live, "data_move: a file written after the start is a running service's", (bad, live))
    dst = {k: v for k, v in src.items() if k != "etc/x"}
    check(data_move.compare(src, dst, start)[0] == ["etc/x: missing"], "data_move: a file missing from a folder nobody wrote since the start is RED")


class CommitMachine:
    """What commit_time.py sees: /data, the run tool, the commit counters (each write adds `per_write` commits and
    `slow` of them over budget)."""

    def __init__(self, slow=0, per_write=3, state="mounted pool rw on nvme1n1p3\n", big="/boot/BITSOS2/SYS/1/INITRD"):
        self.slow, self.per_write, self.state, self.big = slow, per_write, state, big
        self.count = self.slowed = 0
        self.calls = []

    def tool(self, name, a):
        self.calls.append((name, a))
        if name == "read_file":
            return False, json.dumps({"text": self.state})
        if name == "metrics":
            return False, (f"metrics from=1.0 to=9.5 period_s=2 rounds=4 points=1 series=3 more=0\ntime 9.5\n"
                           f"bitsvol.commit.count n {self.count}\nbitsvol.commit.slow n {self.slowed}\nbitsvol.commit.ns ns {self.count * 1000000}\n")
        if name == "log":
            return False, "log next=3 oldest=0 shown=1 missed=0\n#2 [9.0] W bitsvol commit.slow pool=data ns=2400000000 budget_ns=1004000000"
        if name != "run":
            raise ValueError(f"no such tool in the stand-in: {name}")
        cmd = a["args"][1]
        if cmd.startswith("dd "):
            self.count += self.per_write
            self.slowed += self.slow
        if cmd.startswith("find "):
            return False, answer(0, f"{self.big}\n" if self.big else "")
        if cmd.startswith("ionice "):
            return True, "Still running: run (call 9) did not return before its deadline passed."
        return False, answer(0)


def run_main(main, machine, argv):
    """A script's main(argv) against `machine` -> (exit text or None for green, what it printed)."""
    srv = serve(machine)
    printed, code = io.StringIO(), None
    try:
        with contextlib.redirect_stdout(printed):
            main([f"127.0.0.1:{srv.server_address[1]}", *argv])
    except SystemExit as e:
        code = str(e.code)
    finally:
        srv.shutdown()
    return code, printed.getvalue()


def commit_time_cases():
    commit_time.SETTLE_S = 0
    m = CommitMachine()
    code, text = run_main(commit_time.main, m, [])
    check(code is None and "alone: 3 commits, 0 over budget" in text and "with the reader: 3 commits" in text, "commit_time: green when the writes are committed within budget", text)
    check(any(n == "run" and a["args"][1].startswith("rm -rf ") for n, a in m.calls), "commit_time: its folder is removed at the end")
    check(not any(n in ("settings_set", "send_keys") for n, _ in m.calls), "commit_time: changes no setting and types nothing")
    code, text = run_main(commit_time.main, CommitMachine(slow=1), [])
    check(code and "alone: no commit over its budget" in code and "commit.slow" in code, "commit_time: a commit over its budget is RED, with its line", code)
    code, text = run_main(commit_time.main, CommitMachine(per_write=0), [])
    check(code and "the write was committed" in code, "commit_time: a write no commit carried is RED", code)
    m = CommitMachine(state="skipped no room on the stick for data.img\n")
    code, text = run_main(commit_time.main, m, [])
    check(code and "/data is mounted read-write" in code and not any(n == "run" for n, _ in m.calls), "commit_time: no /data: RED before any write", code)
    code, text = run_main(commit_time.main, CommitMachine(big=""), [])
    check(code and "for the reader" in code, "commit_time: no big file on the stick for the reader is RED", code)


def reboot_quiet_cases():
    m = Machine(config="token=x\nmirror=192.168.1.5:6670\n")
    code, _ = run_main(reboot_quiet.main, m, [])
    check(code and "restarts the Mini-PC" in code and not m.calls, "reboot_quiet: without --restart-now nothing is asked of the machine", code)
    m = Machine(config="token=x\n")
    code, _ = run_main(reboot_quiet.main, m, ["--restart-now"])
    check(code and "mirror=" in code and not m.used("reboot") and not m.used("settings_set"), "reboot_quiet: no mirror= in CONFIG.TXT: RED before the restart", code)
    check(reboot_quiet.mirror_port("mirror=10.0.0.2:6670\nx=1\nmirror=10.0.0.3:7000\n") == 7000, "reboot_quiet: the last mirror= line counts")
    line = 'log| 12.0 I block shutdown.done why="mcp-reboot" disks=1 layers=2 quiet={} ms={} budget_ms=5000'
    for q, ms, green in [("true", 40, True), ("false", 40, False), ("true", 5200, False)]:
        ok, what = reboot_quiet.judge(line.format(q, ms))
        check(ok == green, f"reboot_quiet: quiet={q} in {ms} ms of 5000 is {'green' if green else 'RED'}", what)
    check(reboot_quiet.judge("log| 1.0 I block shutdown.done why=reboot quiet=true ms=1 budget_ms=5000") == (False, "no `block shutdown.done why=mcp-reboot` line reached the listener"),
          "reboot_quiet: another restart's line does not count")


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    out = sys.argv[1]
    os.makedirs(out, exist_ok=True)
    os.environ["BITSOS_TOKEN"] = TOKEN
    ktests.STOP_WAIT_S, ktests.POLL_S = 1, 0.05
    judge_and_record()
    machine_put_back(out)
    user_start_cases(out)
    data_move_cases()
    commit_time_cases()
    reboot_quiet_cases()
    print("GREEN: the Mini-PC scripts against the stand-in", flush=True)


if __name__ == "__main__":
    main()

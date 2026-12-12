#!/usr/bin/env python3
"""MC-8a scenario client: the user-space MCP service bitsmcp, the one MCP of BitsOS (wave 65).

Usage:
  service_check.py granted <service port> <token>   the test image's client (paired, full access): 401 for a wrong
                   token, every call journaled, uid 961 under seccomp, oom_score_adj -1000 and the class Interactive
                   (W67 MR), the filter probe, killed and started again (protected and granted again, the old grant gone)
  service_check.py service <service port> <token>   plain HTTP with the token opens nothing (403)
  service_check.py kill <service port> <token> <qmp socket> <serial log>
                   the service killed from the console shell (QEMU's USB keyboard), init starts it again; a root copy
                   of /bin/bitsmcp gets no 'remote' grant at its hello (W67 MR)
Every step prints one line; exit status 0 = green. (Until wave 65 a first mode compared every answer with the
kernel's own plain server; that server is gone, MR's item.)"""
import http.client
import json
import re
import socket
import sys
import time
sys.path.insert(0, __import__("os").path.join(__import__("os").path.dirname(__import__("os").path.abspath(__file__)), "..", "lib"))
import sudo_console  # noqa: E402  (STB: the first start's answer and sudo, host/tests/lib)
sys.path.insert(0, __import__("os").path.dirname(__import__("os").path.abspath(__file__)))
import qmp_type  # noqa: E402  (QEMU's keys pressed together, host/tests/mcp)
import mcp_tls  # noqa: E402
from mcp_scenario import need  # noqa: E402

MODE = sys.argv[1]
next_id = 0


class Client:
    def __init__(self, port, token, wait_s=0):
        self.port, self.token = port, token
        end = time.time() + wait_s
        while True:
            try:
                self.c = mcp_tls.Qemu("127.0.0.1", port, timeout=60)
                self.init = self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "mc8a", "version": "1"}})
                return
            except (OSError, http.client.HTTPException, ValueError) as e:
                if time.time() > end:
                    raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{port}: {e}")
                time.sleep(1)

    def post(self, body, token=None):
        self.c.request("POST", "/mcp", json.dumps(body), {"Authorization": f"Bearer {token or self.token}", "Content-Type": "application/json"})
        r = self.c.getresponse()
        data = r.read()
        return r.status, (json.loads(data) if data else None)

    def rpc(self, method, params=None):
        global next_id
        next_id += 1
        st, j = self.post({"jsonrpc": "2.0", "id": next_id, "method": method, "params": params or {}})
        if st != 200 or "result" not in j:
            raise ValueError(f"{method}: HTTP {st} {j}")
        return j["result"]

    def call(self, name, args=None):
        global next_id
        next_id += 1
        st, j = self.post({"jsonrpc": "2.0", "id": next_id, "method": "tools/call", "params": {"name": name, "arguments": args or {}}})
        if st == 200 and "error" in j:
            # A JSON-RPC error (a bad argument): compared like a result.
            return "rpc-error", json.dumps(j["error"], sort_keys=True)
        if st != 200 or "result" not in j:
            raise ValueError(f"tools/call {name}: HTTP {st} {j}")
        r = j["result"]
        text = "\n".join(i.get("text", "") for i in r["content"] if i["type"] == "text")
        return r["isError"], text

    def tools(self):
        return {t["name"]: t for t in self.rpc("tools/list")["tools"]}


def wait_journal(k):
    end = time.time() + 180
    while "journal" not in k.tools():
        if time.time() > end:
            raise SystemExit("RED: bitsjournal's tool journal not registered within 180 s")
        time.sleep(2)
    print("ok: bitsjournal registered its tool")


def journaled(c, who, args, want):
    end = time.time() + 40
    while True:
        e, t = c.call("events", args)
        if not e and t.startswith("journal events ") and all(w in t for w in want):
            print(f"ok: {who}: the journal has {args['name']} with {' '.join(want)}")
            return
        if time.time() > end:
            raise SystemExit(f"RED: {who}: {args} not in the journal\n{t[:2000]}")
        time.sleep(1)


def service_pid(k):
    e, t = k.call("ps", {})
    for line in t.splitlines():
        if "bitsmcp serve" in line:
            m = re.match(r"\s*(\d+)\s", line)
            if m:
                return int(m.group(1)), line
    return None, t


def wrong_token(port, header="Bearer wrong-token-0000"):
    c = mcp_tls.Qemu("127.0.0.1", port, timeout=30)
    h = {"Content-Type": "application/json"}
    if header is not None:
        h["Authorization"] = header
    c.request("POST", "/mcp", '{"jsonrpc":"2.0","id":1,"method":"ping"}', h)
    r = c.getresponse()
    r.read()
    return r.status


def filter_probe(k):
    # The service's filter on V2 itself: open and socket refused, a thread allowed, execve and fork end it.
    for last in ["exec", "fork"]:
        e, t = k.call("run", {"path": "/bin/bitsmcp", "args": ["filter-probe", last], "timeout_ms": 20000})
        lines = t.splitlines()
        # `run` starts programs as an ordinary user, so the probe has no root to give up (no `drop:` line).
        need(not any(l.startswith("drop:") and l != "drop: uid 961" for l in lines), f"filter-probe {last}: drop", t)
        for want in ["filter: on", "open: errno 1", "socket: errno 1", "thread: ok"]:
            need(want in lines, f"filter-probe {last}: {want}", t)
        need("returned" not in t and "signal 31 (SIGSYS)" in lines[0], f"filter-probe {last}: ended by SIGSYS", t)


def has_remote(grants, pid):
    """Whether the sched tool's `grants=` value ("42:compositor,focus,77:input") gives group `pid` 'remote'."""
    return re.search(rf"(?:^|,){pid}:(?:[a-z]+,)*remote(?:,|$)", grants) is not None


def protected(s, pid, when):
    """W67 MR: bitsmcp is never the OOM killer's choice (oom_score_adj -1000, written by itself while root) and its
    process holds the gate's `remote` grant, so every thread of it runs in the class Interactive (W67-1)."""
    e, t = s.call("read_file", {"path": f"/proc/{pid}/oom_score_adj", "encoding": "text"})
    t = json.loads(t).get("text", "") if t.startswith("{") else t
    need(not e and t.strip() == "-1000", f"{when}: the service (pid {pid}) has oom_score_adj -1000", t)
    e, t = s.call("sched", {"threads": True, "max": 10000})
    need(not e, f"{when}: the sched tool answers", t)
    grants = re.search(r"^interactive .*grants=(\S+)", t, re.M)
    need(grants is not None and has_remote(grants.group(1), pid), f"{when}: the gate granted pid {pid} 'remote'", grants.group(0) if grants else t[:2000])
    rows = [r.split() for r in t.splitlines() if re.match(r"^\d+ ", r)]
    mine = [r for r in rows if len(r) >= 19 and r[17] == str(pid)]
    need(mine and all(r[2] == "interactive" for r in mine), f"{when}: all {len(mine)} threads of pid {pid} run in the class Interactive", "\n".join(" ".join(r) for r in mine) or t[:2000])
    return grants.group(1)


def granted(sport, token):
    """Wave 65: the service alone (the kernel's server is gone), the client paired and granted by the test image:
    every check of the former mcp=both boot that does not compare with the kernel's server, through the service."""
    s = Client(sport, token, wait_s=150)
    need(wrong_token(sport) == 401, "a wrong token gets 401 from the service")
    need(wrong_token(sport, None) == 401, "no token gets 401 from the service")
    need("user-space service bitsmcp" in s.init["instructions"], "initialize says it is the user-space service")
    e, t = s.call("access_status", {})
    need(not e and t.startswith("full access"), "the test image's client has full access", t)
    e, t = s.call("hw_info", {"section": "cpu"})
    need(not e and "cpu vendor=" in t, "hw_info through the service", t)
    wait_journal(s)
    # Every action through the service is in the journal: tool, the caller's address, the result.
    calls = {"subsystem": "mcp", "name": "svc.call", "fields": "tool=hw_info", "since": "1"}
    journaled(s, "service", calls, ["tool=hw_info", "peer=10.0.2.2:", "result=ok"])
    pid, line = service_pid(s)
    need(pid is not None, "ps shows bitsmcp serve", line)
    e, st = s.call("read_file", {"path": f"/proc/{pid}/status", "encoding": "text"})
    st = json.loads(st).get("text", "") if st.startswith("{") else st
    need(re.search(r"^Uid:\s+961\s+961\s+961", st, re.M) is not None, "the service runs as uid 961", st)
    need(re.search(r"^Seccomp:\s+2", st, re.M) is not None, "the service runs under a seccomp filter", st)
    need(re.search(r"^NoNewPrivs:\s+1", st, re.M) is not None or "NoNewPrivs" not in st, "no_new_privs is set", st)
    protected(s, pid, "first start")
    filter_probe(s)
    # The kill goes through the service it kills: its answer may not come back.
    try:
        e, t = s.call("kill", {"pid": pid, "signal": "SIGKILL"})
        need(not e, f"killed the service (pid {pid})", t)
    except (OSError, http.client.HTTPException, ValueError) as x:
        print(f"ok: the service (pid {pid}) went down with its own kill's answer ({x})")
    s2 = Client(sport, token, wait_s=30)
    e, t = s2.call("hw_info", {"section": "cpu"})
    need(not e, "the service answers again after its restart", t)
    pid2, line = service_pid(s2)
    need(pid2 is not None and pid2 != pid, f"init started a new service (pid {pid2})", line)
    g = protected(s2, pid2, "after the restart")
    need(not has_remote(g, pid), f"the killed service's grant (pid {pid}) ended with it", g)
    print(f"killed={pid} restarted={pid2}")


def plain_status(port, token, method="initialize", wait_s=0):
    """The HTTP status of one plain request with `token` (None: the service did not answer within wait_s)."""
    end = time.time() + wait_s
    while True:
        try:
            # Plain on purpose: this asks whether plain HTTP opens anything (it must not).
            c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
            c.request("POST", "/mcp", json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": {}}), {"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
            r = c.getresponse()
            r.read()
            return r.status
        except (OSError, http.client.HTTPException):
            if time.time() > end:
                return None
            time.sleep(1)


def answers(sport, wait_s):
    """The service answers over TLS (a wrong token's 401) within wait_s."""
    end = time.time() + wait_s
    while True:
        try:
            return wrong_token(sport) == 401
        except (OSError, http.client.HTTPException):
            if time.time() > end:
                return False
            time.sleep(1)


def service(sport, token):
    # MC-10: under mcp=service with a client paired (the test image's), plain HTTP gets nothing back, not even with
    # the right token; before any pairing it carries only the pairing (403: host/tests/mcp/80-tls.sh, boot 1).
    need(answers(sport, 150), "the service answers over TLS")
    for m in ("initialize", "tools/list", "tools/call"):
        need(plain_status(sport, token, m) is None, f"plain HTTP with the right token gets no answer for {m} (mcp=service, a client paired)")
    need(wrong_token(sport) == 401, "a wrong token gets 401")
    need(wrong_token(sport, None) == 401, "no token gets 401")


# The keys `kill -9 <pid>` needs (QEMU qcodes; V2's console layout is German: '-' sits where the US slash is).
KEYS = {c: [c] for c in "abcdefghijklmnopqrstuvwx0123456789"}
KEYS.update({" ": ["spc"], "-": ["slash"], "\n": ["ret"]})


class Qmp:
    def __init__(self, path):
        end = time.time() + 60
        while True:
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.settimeout(30)
                self.s.connect(path)
                break
            except OSError:
                if time.time() > end:
                    raise SystemExit("RED: no QMP socket")
                time.sleep(0.5)
        self.f = self.s.makefile("rw")
        self.f.readline()
        self.cmd("qmp_capabilities")

    def cmd(self, name, args=None):
        self.f.write(json.dumps({"execute": name, "arguments": args or {}}) + "\n")
        self.f.flush()
        while True:
            r = json.loads(self.f.readline())
            if "return" in r:
                return r["return"]
            if "error" in r:
                raise SystemExit(f"RED: qmp {name}: {r['error']}")

    def type(self, text):
        for ch in text:
            self.cmd("send-key", {"keys": [{"type": "qcode", "data": n} for n in KEYS[ch]], "hold-time": 40})
            time.sleep(0.08)


def serial(path):
    with open(path, "rb") as f:
        return f.read().decode("utf-8", "replace")


def started_pids(path):
    return [int(p) for p in re.findall(r"init: started the MCP service \S+ \(pid (\d+)\)", serial(path))]


def kill(sport, token, qmp_path, log):
    # mcp=service has no second way in through MCP: the console shell (root) kills the service by pid.
    need(answers(sport, 60), "the service answers over TLS")
    pids = started_pids(log)
    need(pids, "init started the service", "")
    pid = pids[-1]
    end = time.time() + 120
    while not re.search(r"init: (started the console shell|first start: asking)", serial(log)):
        if time.time() > end:
            raise SystemExit("RED: no console shell to type into")
        time.sleep(1)
    q = Qmp(qmp_path)
    # STB: no MCP answers here (mcp=service): the serial log's console and QEMU's keyboard answer the first start
    # and make the console root's through Alt+Up and sudo.
    sudo_console.to_root_qmp(lambda: serial(log), lambda names: qmp_type.press(q.cmd, names), q.type)
    ended = re.compile(rf"init: bitsmcp \(pid {pid}\) ended")
    for _ in range(3):
        q.type("\n")
        q.type(f"kill -9 {pid}\n")
        until = time.time() + 15
        while time.time() < until and not ended.search(serial(log)):
            time.sleep(0.5)
        if ended.search(serial(log)):
            break
    need(ended.search(serial(log)) is not None, f"the console shell killed the service (pid {pid}) and init saw it end")
    need(answers(sport, 60), "the service answers again after its restart (over TLS)")
    new = [p for p in started_pids(log) if p != pid]
    need(new, f"init started a new service (pid {new[-1] if new else '?'})")
    print(f"killed={pid} restarted={new[-1]}")
    copy_gets_no_grant(q, log)


def copy_gets_no_grant(q, log):
    """W67 MR: the gate's hello gives 'remote' (the class Interactive) only to the boot's own /bin/bitsmcp. A root
    copy reads the keys, opens the gate and says hello, gets its answer without the grant (the kernel says why),
    and ends at bind (the service holds port 8765)."""
    mark = len(serial(log))
    qmp_type.type_text(q.cmd, "cp /bin/bitsmcp /tmp/bm\n")
    time.sleep(1)
    qmp_type.type_text(q.cmd, "/tmp/bm serve\n")
    end = time.time() + 30
    refused = re.compile(r"mcp svc\.class_refused .*does not run the boot's /bin/bitsmcp")
    ended = re.compile(r"bitsmcp: listen on port 8765 with the reserve: ")
    while time.time() < end and not (refused.search(serial(log), mark) and ended.search(serial(log), mark)):
        time.sleep(0.5)
    tail = "\n".join(serial(log)[mark:].splitlines()[-30:])
    need(refused.search(serial(log), mark) is not None, "a root copy of /bin/bitsmcp gets its hello answered without 'remote' (the kernel says why)", tail)
    need(ended.search(serial(log), mark) is not None, "the copy got past its hello and ended at bind (port 8765 is the service's)", tail)
    need(re.search(r"mcp svc\.class pid=", serial(log)[mark:]) is None, "no process was granted 'remote' since", tail)


if MODE == "granted":
    granted(int(sys.argv[2]), sys.argv[3])
elif MODE == "service":
    service(int(sys.argv[2]), sys.argv[3])
elif MODE == "kill":
    kill(int(sys.argv[2]), sys.argv[3], sys.argv[4], sys.argv[5])
else:
    raise SystemExit("usage: service_check.py granted SPORT TOKEN | service SPORT TOKEN | kill SPORT TOKEN QMP SERIAL")
print(f"service check {MODE}: green")

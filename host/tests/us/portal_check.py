#!/usr/bin/env python3
"""Wave 62 through MCP (`run` is uid 1000): the session bus and the portal as init starts them on V2 (95-portal.sh).

Usage: portal_check.py <mcp host port> <token>
"""
import http.client
import json
import re
import sys
import time
sys.path.insert(0, __import__("os").path.join(__import__("os").path.dirname(__import__("os").path.abspath(__file__)), "..", "lib"))
import mcp_tls  # noqa: E402

PORT, TOKEN = int(sys.argv[1]), sys.argv[2]
BUS = "/run/user/1000/session/bus"
ADDR = "unix:path=" + BUS
next_id = 0


def need(cond, what, detail=""):
    if not cond:
        raise SystemExit(f"RED: {what}{': ' + str(detail)[-3000:] if detail else ''}")
    print(f"ok: {what}", flush=True)


def rpc(c, method, params=None):
    global next_id
    next_id += 1
    body = {"jsonrpc": "2.0", "id": next_id, "method": method, "params": params or {}}
    c.request("POST", "/mcp", json.dumps(body), {"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"})
    r = c.getresponse()
    data = r.read()
    if r.status != 200:
        raise ValueError(f"{method}: HTTP {r.status} {data[:200]}")
    return json.loads(data)


def connect(wait_s):
    end = time.time() + wait_s
    while True:
        try:
            c = mcp_tls.Qemu("127.0.0.1", PORT, timeout=300)
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "us-portal", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if time.time() > end:
                raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{PORT}: {e}")
            time.sleep(1)


def run(c, path, args, timeout_ms=60000):
    """(exit code, stdout, stderr) of a program as uid 1000."""
    j = rpc(c, "tools/call", {"name": "run", "arguments": {"path": path, "args": args, "timeout_ms": timeout_ms}})
    text = "\n".join(i.get("text", "") for i in j.get("result", {}).get("content", []) if i.get("type") == "text")
    m = re.match(r"pid \d+ ended: exit (\d+)\n--- stdout \(\d+ bytes\) ---\n(.*)\n?--- stderr \(\d+ bytes\) ---\n(.*)", text, re.S)
    if j.get("result", {}).get("isError") or not m:
        raise SystemExit(f"RED: {path} {args!r}: {text[:3000]}")
    return int(m.group(1)), m.group(2), m.group(3)


def sh(c, script):
    return run(c, "/bin/sh", ["-c", script])


def client(c, flow):
    code, out, err = run(c, "/bin/portald-client", [ADDR, flow], 120000)
    return code, [json.loads(l) for l in out.splitlines() if l.startswith("{")], out + err


def main():
    c = connect(600)
    end = time.time() + 300
    while sh(c, f"test -S {BUS}")[0] != 0:
        if time.time() > end:
            _, log, _ = sh(c, "dmesg 2>/dev/null | grep -i portald | tail -20")
            raise SystemExit(f"RED: init's portald put no bus at {BUS} within 300 s: {log}")
        time.sleep(2)
    need(True, f"init started portald: its bus is at {BUS}")
    _, out, _ = sh(c, f"stat -c '%a %u %F' {BUS} /run/user/1000/session; ls -A /run/user/1000/session")
    lines = out.splitlines()
    need(lines[:2] == ["600 1000 socket", "700 1000 directory"], "the bus socket is 0600 and its folder 0700, both the person's", out)
    need(lines[2:] == ["bus"], "no temporary socket stays beside it", out)
    _, out, _ = sh(c, "for p in $(pidof portald); do grep -E '^(Uid|Gid):' /proc/$p/status; done")
    uids = [l.split()[1:] for l in out.splitlines() if l.startswith("Uid:")]
    need(uids and all(u == ["1000"] * 4 for u in uids), "portald runs as uid 1000 (real, effective, saved, fs)", out)
    code, steps, raw = client(c, "unknown")
    need(code == 0 and sum("UnknownInterface" in (s.get("error") or "") for s in steps) == 8, "the other portals answer unknown", raw)
    done = [s for s in steps if s.get("step") == "unknown_done"]
    need(done and done[0]["ms"] < 5000, "and at once, none waits for an answer that never comes", raw)
    code, steps, raw = client(c, "own")
    need(code == 0 and "AccessDenied" in (steps[0].get("error") or "") and steps[1].get("reply") == "Exists" and steps[2]["owner"] != steps[2]["me"],
         "no program owns a name; the portal's name stays portald's", raw)
    code, steps, raw = client(c, "chromium")
    need(code == 0 and steps[0].get("version") == 4 and steps[0].get("as_predicted") is True, "Chromium's calls: version 4, the predicted Request", raw)
    need(steps[1].get("code") == 2, "a request whose program has no window ends with response 2 at once (no dialog guessed)", raw)
    _, out, _ = sh(c, "pidof portald")
    need(out.strip() != "", "portald still runs", out)
    print("GREEN: the session bus and the portal as init starts them")


main()

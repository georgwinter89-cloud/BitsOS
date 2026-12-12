#!/usr/bin/env python3
"""NW-4 scenario client: the MCP lifeline over QEMU's hostfwd, against the real kernel stack (virtio-net or igb).
Wave 65: MCP is bitsmcp over TLS; V1's HTTP transport cases went with the kernel's own listener (bitsmcp's
transport: its host tests, user/services/bitsmcp/tests/wire.rs). W67 MR: bitsmcp's listener has the reserve
(TCP_BITSOS_RESERVE), so the pressure step is back.

Usage:
  lifeline.py reserve <port> <token> <log> <sink>  1,000 kernel connections + no socket memory, bitsmcp still takes 3
  lifeline.py busy <port> <token>                  a CPU spins 20 s (ktest nw.busy.spin), MCP answers meanwhile
  lifeline.py link <port> <token> <qmp> <netdev>   the cable out 10 s (QMP set_link), MCP back by itself
  lifeline.py up <port> <token> <seconds>          waits until MCP answers `log`

Exit status 0 = green; every step prints one line ("ok: ..." or "RED: ...")."""
import http.client
import json
import re
import socket
import sys
import threading
import time
sys.path.insert(0, __import__("os").path.join(__import__("os").path.dirname(__import__("os").path.abspath(__file__)), "..", "lib"))
import mcp_tls  # noqa: E402
from mcp_scenario import need  # noqa: E402

PING = '{"jsonrpc":"2.0","id":1,"method":"ping"}'


# ------------------------------------------------------------------------------------------------------------
# MCP calls (one connection per request, as V1's mcp-call.mjs)

def call(port, token, name, args=None, timeout=30):
    c = mcp_tls.Qemu("127.0.0.1", port, timeout=timeout)
    try:
        body = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args or {}}}
        c.request("POST", "/mcp", json.dumps(body), {"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
        r = c.getresponse()
        data = r.read()
        if r.status != 200:
            raise ValueError(f"HTTP {r.status}")
        j = json.loads(data)
        if "result" not in j:
            raise ValueError(f"{j}")
        text = "\n".join(i.get("text", "") for i in j["result"]["content"] if i["type"] == "text")
        return j["result"]["isError"], text
    finally:
        c.close()


def wait_up(port, token, seconds, per_try=5):
    end = time.time() + seconds
    last = None
    while time.time() < end:
        try:
            err, _ = call(port, token, "log", {"max": 1}, timeout=per_try)
            if not err:
                return True
        except (OSError, http.client.HTTPException, ValueError) as e:
            last = e
        time.sleep(0.5)
    print(f"note: last error {last}")
    return False


# ------------------------------------------------------------------------------------------------------------
# bitsmcp's reserve under socket-memory pressure (W67 MR, V2-PLAN §6).

def sink(port, stop):
    """Takes and holds every connection the guest's ktest makes (it reaches this as 10.0.2.2:<port>)."""
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", port))
    srv.listen(4096)
    srv.settimeout(0.5)
    held = []
    while not stop.is_set():
        try:
            s, _ = srv.accept()
            held.append(s)
        except socket.timeout:
            pass
    print(f"note: sink held {len(held)} connections")
    for s in held:
        s.close()
    srv.close()


def wait_log(path, pattern, seconds):
    end = time.time() + seconds
    while time.time() < end:
        try:
            with open(path, "rb") as f:
                if pattern.encode() in f.read():
                    return True
        except OSError:
            pass
        time.sleep(0.5)
    return False


def three_side_by_side(port, token):
    """Three TLS connections open at once (each accepted before any request goes), then `log` on each."""
    cs = [mcp_tls.Qemu("127.0.0.1", port, timeout=30) for _ in range(3)]
    try:
        for c in cs:
            c.connect()
        body = json.dumps({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "log", "arguments": {"max": 3}}})
        for c in cs:
            c.request("POST", "/mcp", body, {"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
        out = []
        for c in cs:
            r = c.getresponse()
            data = r.read()
            out.append((r.status, b'"isError":false' in data))
        return out
    finally:
        for c in cs:
            c.close()


def kept_as_the_desk_sees_it(port, token):
    """net_info's kept line, which the desk reads over MCP: per card bitsmcp's 4 listening sockets
    (PROG_PRECREATE) and 3 spares (RESERVE_MIN) made. (How many are idle right now depends on this very call's
    connection, which took one.)"""
    err, t = call(port, token, "net_info")
    cards = sum(1 for line in t.splitlines() if " irq=" in line)
    m = re.search(r"^kept made=(\d+) idle=(\d+) spare=(\d+) cap=(\d+)", t, re.M)
    need(not err and cards >= 1 and m and int(m[3]) == 3 * cards and int(m[1]) >= 7 * cards,
         f"net_info shows bitsmcp's reserve on {cards} card(s): 3 spares and 4 listening sockets each", t)


def reserve(port, token, log, sink_port):
    stop = threading.Event()
    threading.Thread(target=sink, args=(sink_port, stop), daemon=True).start()
    need(wait_up(port, token, 120), "MCP answers")
    kept_as_the_desk_sees_it(port, token)
    result = {}

    def run_ktest():
        try:
            result["r"] = call(port, token, "ktest", {"filter": "nw.reserve.pressure", "timeout_ms": 240000}, timeout=260)
        except Exception as e:  # noqa: BLE001 - reported below
            result["e"] = e

    t = threading.Thread(target=run_ktest)
    t.start()
    need(wait_log(log, "ktest.reserve_pressure_ready", 180), "guest holds 1,000 connections and refuses socket memory")
    for rnd in range(3):
        try:
            answers = three_side_by_side(port, token)
        except (OSError, http.client.HTTPException) as e:
            answers = [repr(e)]
        need(answers == [(200, True)] * 3, f"round {rnd + 1}: 3 connections side by side, each answered `log`", answers)
        time.sleep(1)
    t.join(300)
    stop.set()
    need("r" in result and not result["r"][0] and "failed=0" in result["r"][1] and "passed=1" in result["r"][1],
         "ktest nw.reserve.pressure passed", result)


# ------------------------------------------------------------------------------------------------------------
# A CPU busy 20 s (no yield): MCP keeps answering on another connection.

def busy(port, token):
    need(wait_up(port, token, 120), "MCP answers")
    result = {}

    def spin():
        try:
            result["r"] = call(port, token, "ktest", {"filter": "nw.busy.spin", "timeout_ms": 60000}, timeout=90)
        except Exception as e:  # noqa: BLE001
            result["e"] = e

    t = threading.Thread(target=spin)
    t.start()
    time.sleep(2)
    worst, n = 0.0, 0
    end = time.time() + 15
    while time.time() < end:
        t0 = time.time()
        err, _ = call(port, token, "log", {"max": 1}, timeout=10)
        need_ok = not err
        if not need_ok:
            raise SystemExit("RED: log failed while a CPU spins")
        worst = max(worst, time.time() - t0)
        n += 1
        time.sleep(0.2)
    t.join(120)
    need(n >= 20, f"{n} log calls answered while a CPU spun (worst {worst * 1000:.0f} ms; QEMU timing not judged)")
    need("r" in result and "failed=0" in result["r"][1] and "passed=1" in result["r"][1], "ktest nw.busy.spin passed", result)


# ------------------------------------------------------------------------------------------------------------
# The cable out for 10 s and back.

def qmp(path, netdev, up):
    s = socket.socket(socket.AF_UNIX)
    s.connect(path)
    f = s.makefile("rw")
    f.readline()
    for c in ({"execute": "qmp_capabilities"}, {"execute": "set_link", "arguments": {"name": netdev, "up": up}}):
        f.write(json.dumps(c) + "\n")
        f.flush()
        r = json.loads(f.readline())
        while "event" in r:
            r = json.loads(f.readline())
        if "error" in r:
            raise SystemExit(f"RED: QMP {c}: {r}")
    s.close()


def msi_counts(port, token):
    err, t = call(port, token, "hw_info", {"section": "msi"})
    return t if not err else ""


def link(port, token, qmp_path, netdev):
    need(wait_up(port, token, 120), "MCP answers")
    before = msi_counts(port, token)
    print("note: " + " | ".join(l.strip() for l in before.splitlines() if "count" in l))
    qmp(qmp_path, netdev, False)
    print("note: cable out", flush=True)
    time.sleep(10)
    qmp(qmp_path, netdev, True)
    t0 = time.time()
    print("note: cable back", flush=True)
    need(wait_up(port, token, 60, per_try=3), f"MCP back by itself {time.time() - t0:.1f} s after the cable came back")
    err, t = call(port, token, "net_info")
    need(not err and "addr=10.0.2.15/24" in t, "the lease is back", t)
    after = msi_counts(port, token)
    print("note: " + " | ".join(l.strip() for l in after.splitlines() if "count" in l))


def main():
    mode, port, token = sys.argv[1], int(sys.argv[2]), sys.argv[3]
    if mode == "reserve":
        reserve(port, token, sys.argv[4], int(sys.argv[5]))
    elif mode == "busy":
        busy(port, token)
    elif mode == "link":
        link(port, token, sys.argv[4], sys.argv[5])
    elif mode == "up":
        need(wait_up(port, token, int(sys.argv[4])), "MCP answers")
    else:
        raise SystemExit(f"unknown mode {mode}")


if __name__ == "__main__":
    main()

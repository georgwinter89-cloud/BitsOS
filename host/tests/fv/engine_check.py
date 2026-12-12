#!/usr/bin/env python3
"""Wave 60 FE through MCP (`run` is uid 1000): the file view's engine on V2 (10-engine.sh).

Usage: engine_check.py <mcp host port> <token> <run dir>
"""
import http.client
import json
import os
import re
import sys
import time
sys.path.insert(0, __import__("os").path.join(__import__("os").path.dirname(__import__("os").path.abspath(__file__)), "..", "lib"))
import mcp_tls  # noqa: E402

PORT, TOKEN, RUN_DIR = int(sys.argv[1]), sys.argv[2], sys.argv[3]
EXT = "/data/home/1000/fv"
HOME_DIRS = ["Desktop", "Downloads", "Dokumente", "Bilder", "Musik", "Videos"]
FAT = "/boot/BITSOS2/home/fv"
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
            c = mcp_tls.Qemu("127.0.0.1", PORT, timeout=900)
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "fv-engine", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if time.time() > end:
                raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{PORT}: {e}")
            time.sleep(1)


def text_of(j):
    return "\n".join(i.get("text", "") for i in j.get("result", {}).get("content", []) if i.get("type") == "text")


def run(c, path, args, timeout_ms=120000):
    """(exit code, stdout, stderr) of a program as uid 1000."""
    j = rpc(c, "tools/call", {"name": "run", "arguments": {"path": path, "args": args, "timeout_ms": timeout_ms}})
    text = text_of(j)
    m = re.match(r"pid \d+ ended: exit (\d+)\n--- stdout \(\d+ bytes\) ---\n(.*)\n?--- stderr \(\d+ bytes\) ---\n(.*)", text, re.S)
    if j.get("result", {}).get("isError") or not m:
        raise SystemExit(f"RED: {path} {args!r}: {text[:3000]}")
    return int(m.group(1)), m.group(2), m.group(3)


def ok(c, script):
    code, out, err = run(c, "/bin/sh", ["-c", script])
    need(code == 0, f"sh: {script[:90]}", out + err)
    return out


def restore(c, fs, entry):
    said = ok(c, f"exec 3<>/dev/bitsos/papierkorb && printf 'restore\\n{fs}\\n%s\\n' {os.path.basename(entry)} >&3 && cat <&3")
    need(said == "moved=1\n", f"the entry {entry} comes back through the node", said)


def main():
    c = connect(600)
    # The data volume and the stick's home appear a little after MCP (init's rounds).
    end = time.time() + 300
    while run(c, "/bin/sh", ["-c", "test -d /data/home/1000 && test -d /boot/BITSOS2/home"])[0] != 0:
        if time.time() > end:
            raise SystemExit("RED: /data/home/1000 or /boot/BITSOS2/home never came")
        time.sleep(2)
    ok(c, f"rm -rf {EXT} {FAT} && mkdir -p {EXT} {FAT} && id -u")
    # Georg 27.11.: the kernel made the six folders the file view pins in the home, the person's.
    for name in HOME_DIRS:
        got = ok(c, f"test -d /data/home/1000/{name} && stat -c %u /data/home/1000/{name}")
        need(got.strip() == "1000", f"/data/home/1000/{name} is the person's", got)
    code, out, err = run(c, "/bin/bitsfiles-check", [EXT, FAT], timeout_ms=900000)
    print(out, flush=True)
    need(code == 0 and "GREEN:" in out, "bitsfiles-check is green", out + err)
    trashed = dict(re.findall(r"^trashed-(ext|fat) (\S+)$", out, re.M))
    need(set(trashed) == {"ext", "fat"}, "both Papierkorb entries are named", out)
    listed = json.loads(ok(c, "bits --json papierkorb liste"))
    ids = {e["id"] for e in listed.get("entries", [])}
    need({os.path.basename(trashed["ext"]), os.path.basename(trashed["fat"])} <= ids, "bits papierkorb lists the file view's entries", listed)
    view = [e for e in listed.get("entries", []) if e["id"] in {os.path.basename(trashed["ext"]), os.path.basename(trashed["fat"])}]
    need(all(e.get("command") == "Dateiansicht" for e in view), "the list names the file view's removals Dateiansicht", view)
    others = [e.get("command") for e in listed.get("entries", []) if e.get("chat") == "fv-chat"]
    need(others == ["rm"], "the remover with a chat (the assistant's way) stays rm", listed)
    restore(c, "/data", trashed["ext"])
    got = ok(c, f"cat {EXT}/src/Ordner/innen/x.txt")
    need(got.rstrip("\n") == "innen", "the deleted folder is back on ext4 byte for byte", repr(got))
    # The replaced Hafen.JPG meets Hafen.jpg on FAT: the new one is put aside first, then the old one comes back.
    ok(c, f"mv {FAT}/Hafen.jpg {FAT}/neu.jpg")
    restore(c, "/boot", trashed["fat"])
    got = ok(c, f"cat {FAT}/Hafen.JPG")
    need(got.rstrip("\n") == "gross", "the replaced file is back on FAT", repr(got))
    ok(c, f"rm -rf {EXT} {FAT}")


if __name__ == "__main__":
    main()

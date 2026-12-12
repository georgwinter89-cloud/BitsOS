#!/usr/bin/env python3
"""The MCP client of the dr scenario scripts (v2_radv.py, v2_libdrm.py): JSON-RPC 2.0 over POST /mcp with the
run's bearer token. Reads the scripts' arguments at import: <mcp host port> <token> <qmp socket or none> <run dir>
<reference dir>."""
import base64
import http.client
import json
import sys
import time
sys.path.insert(0, __import__("os").path.join(__import__("os").path.dirname(__import__("os").path.abspath(__file__)), "..", "lib"))
import mcp_tls  # noqa: E402

PORT, TOKEN, RUN = int(sys.argv[1]), sys.argv[2], sys.argv[4]
# The environment the dr scripts ran their programs with since DR-2 (it came from wy's client, removed in wave 41);
# vkcube's Wayland try reads the two Wayland names, so they stay as they were.
ENV = {"PATH": "/bin:/usr/bin:/boot/BITSOS2/bin", "HOME": "/", "XDG_RUNTIME_DIR": "/tmp/wy", "WAYLAND_DISPLAY": "wayland-1"}
next_id = 0


def need(cond, what, detail=""):
    if not cond:
        raise SystemExit(f"RED: {what}\n{detail}")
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
            c = mcp_tls.Qemu("127.0.0.1", PORT, timeout=120)
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "dr", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if time.time() > end:
                raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{PORT}: {e}")
            time.sleep(1)


def call(c, name, args=None):
    """(isError, text, images) of one tool call; a JSON-RPC error is an error with its text."""
    j = rpc(c, "tools/call", {"name": name, "arguments": args or {}})
    if "error" in j:
        return True, f"rpc error {j['error']}", []
    r = j["result"]
    text = "\n".join(i.get("text", "") for i in r["content"] if i["type"] == "text")
    images = [base64.b64decode(i["data"]) for i in r["content"] if i["type"] == "image"]
    return r["isError"], text, images


def read_file_all(c, path, out):
    """Writes the whole of V2's file PATH into the binary file object OUT, read_file's pieces in turn (text or
    base64, next_offset); None, or the error text of the piece that failed."""
    off = 0
    while True:
        err, text, _ = call(c, "read_file", {"path": path, "offset": off, "length": 2 << 20})
        if err:
            return f"read_file {path} at {off}: {text}"
        j = json.loads(text)
        piece = j["text"].encode() if "text" in j else base64.b64decode(j["data"])
        out.write(piece)
        if j.get("eof", True):
            return None
        off = int(j.get("next_offset", off + len(piece)))

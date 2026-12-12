#!/usr/bin/env python3
"""The common steps of a QEMU scenario's checker that drives the guest over MCP (mcp_tls.Qemu): a verdict line
(`need`), JSON-RPC calls, the first connection (retried while the guest boots), a tool call whose error is red, and a
program run as uid 1000 through bitsmcp's `run` tool. W67 (JM) made it for host/tests/fs/jam_check.py, and
ul/reap_check.py (DK) uses it too; the older checkers (fs/data_scenario.py, fs/preload_scenario.py,
fs/papierkorb_check.py) still carry copies. nw/lifeline.py and mcp/service_check.py take `need` from here but keep
their own calls, as those really differ: lifeline opens one connection per call, service_check compares error answers
instead of ending red on them."""
import http.client
import json
import os
import re
import sys
import time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import mcp_tls  # noqa: E402


def need(cond, what, detail=""):
    """`ok: what`, or the scenario ends red with what and the tail of `detail`."""
    if not cond:
        raise SystemExit(f"RED: {what}{': ' + str(detail)[-3000:] if detail else ''}")
    print(f"ok: {what}", flush=True)


class Session:
    """One MCP connection to the guest's bitsmcp on 127.0.0.1:`port` with the scenario's bearer `token`."""

    def __init__(self, port, token, client, wait_s, timeout):
        """Connects and initializes, retrying for `wait_s` (the guest boots); `timeout`: each call's socket bound."""
        self.port, self.token, self.next_id = port, token, 0
        end = time.time() + wait_s
        while True:
            try:
                self.c = mcp_tls.Qemu("127.0.0.1", port, timeout=timeout)
                self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": client, "version": "1"}})
                return
            except (OSError, http.client.HTTPException, ValueError) as e:
                if time.time() > end:
                    raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{port}: {e}")
                time.sleep(1)

    def rpc(self, method, params=None):
        self.next_id += 1
        body = {"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params or {}}
        self.c.request("POST", "/mcp", json.dumps(body), {"Authorization": f"Bearer {self.token}", "Content-Type": "application/json"})
        r = self.c.getresponse()
        data = r.read()
        if r.status != 200:
            raise ValueError(f"{method}: HTTP {r.status} {data[:200]}")
        return json.loads(data)

    def tool(self, name, args):
        """The text of tool `name`'s answer; its error ends the scenario red."""
        j = self.rpc("tools/call", {"name": name, "arguments": args})
        text = "\n".join(i.get("text", "") for i in j.get("result", {}).get("content", []) if i.get("type") == "text")
        if j.get("result", {}).get("isError"):
            raise SystemExit(f"RED: {name} {args}: {text[:1500]}")
        return text

    def run(self, path, args, timeout_ms):
        """(exit code, stdout, stderr) of a program run as uid 1000."""
        text = self.tool("run", {"path": path, "args": args, "timeout_ms": timeout_ms})
        m = re.match(r"pid \d+ ended: exit (\d+)\n--- stdout \(\d+ bytes\) ---\n(.*)\n?--- stderr \(\d+ bytes\) ---\n(.*)", text, re.S)
        need(m is not None, f"{path} ended", text[:1500])
        return int(m.group(1)), m.group(2), m.group(3)

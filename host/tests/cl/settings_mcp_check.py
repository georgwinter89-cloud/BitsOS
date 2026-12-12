#!/usr/bin/env python3
"""CL-2 on V2 through MCP: settingsd (in the image, started by init as uid 0 since INT-W3)
registers settings_list/describe/get/set/undo/history with the kernel (MC-6); every key MCP may change is set, read
back and undone through the tools (the AI's settings are refused, not_desktop, and without the desk's full access the
system settings, needs_root: settingsd's rules.rs), R8 switches are refused with CONFIG.TXT byte-identical, a confirm-free journal shows
source mcp, and when settingsd is killed its tools go with it and come back from init's restart (a new service_pid).
Wave 65 (W65-1): the test image's key has full access (`c`, the run's main client); its second key, paired without
it (`u`), is the client the refusals are about: its changes go to the installer, whose test confirmer says yes, and
then settingsd's rules refuse them. The AI's settings are refused to the full-access client too (W65-2), and full
access may change a system setting (MC-10: root's rights for them).

Usage: settings_mcp_check.py <mcp host port> <token> <settingsd binary> <run dir>
"""
import base64
import http.client
import json
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import settings_rules  # noqa: E402
sys.path.insert(0, __import__("os").path.join(__import__("os").path.dirname(__import__("os").path.abspath(__file__)), "..", "lib"))
import mcp_tls  # noqa: E402

PORT, TOKEN, BIN, RUN_DIR = int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]
SD = "/bin/settingsd"  # in the image since INT-W3; init (pid 1) starts and restarts it
TOOLS = ["settings_list", "settings_describe", "settings_get", "settings_set", "settings_undo", "settings_history"]
SAFETY = {"settings_set": "change", "settings_undo": "change"}
next_id = 0


def need(cond, what, detail=""):
    if not cond:
        raise SystemExit(f"RED: {what}{': ' + str(detail)[:600] if detail else ''}")
    print(f"ok: {what}")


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
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "cl2", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if time.time() > end:
                raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{PORT}: {e}")
            time.sleep(1)


def ucall(name, args):
    """One call of the second key, on a connection of its own (its calls are far apart; bitsmcp closes an idle one)."""
    u = mcp_tls.Qemu("127.0.0.1", PORT, timeout=120, store=mcp_tls.ungranted_store())
    try:
        return call(u, name, args)
    finally:
        u.close()


def call(c, name, args=None):
    j = rpc(c, "tools/call", {"name": name, "arguments": args or {}})
    if "error" in j:
        return True, f"rpc error {j['error']}"
    r = j["result"]
    return r["isError"], "\n".join(i.get("text", "") for i in r["content"] if i["type"] == "text")


def ok(c, name, args=None):
    err, text = call(c, name, args)
    if err:
        raise SystemExit(f"RED: {name} {args}: {text[:600]}")
    return json.loads(text)


def listed(c):
    tools = rpc(c, "tools/list")["result"]["tools"]
    return {t["name"]: t for t in tools if t["name"].startswith("settings_")}


def wait_tools(c, present, wait_s=60):
    end = time.time() + wait_s
    while True:
        t = listed(c)
        if (len(t) == len(TOOLS)) == present:
            return t
        if time.time() > end:
            raise SystemExit(f"RED: settings tools {'missing' if present else 'still listed'}: {sorted(t)}")
        time.sleep(0.5)


def sample(d):
    s, default = d["schema"], d["default"]
    t = s["type"]
    if t == "bool":
        return not default
    if t == "int":
        return s["min"] if default == s["max"] else s["max"]
    if t == "choice":
        # A key with one choice has no other value (cl/20: "fixed keys keep their one value").
        return next((x for x in s["choices"] if x != default), None)
    if t == "color":
        return "#123abc"
    # The provider list and the roles take provider names only (settingsd providers.rs, CL-5s).
    if t == "text" and (d["key"] == "ai.providers" or d["key"].startswith("ai.role.")):
        return "probe"
    if t == "text":
        return "Test Font"
    if t == "logspec":
        return "warn,net=debug"
    raise SystemExit(f"RED: no sample for {d['key']}")


# Keys whose loosening is Georg's own yes (settingsd leash.rs): through MCP a change that allows more is refused
# with not_confirmer, also as an undo. cl/20 checks the rule key by key; here it only must not be taken for a fault.
# The AI's settings and the system settings as the reference draws them (settings_rules): MCP changes no AI
# setting (not_desktop) and, without the desk's full access, no system setting (needs_root).
settings_rules.check_rules_rs()


def leashed(key):
    return key.startswith("context.")


def read_file(c, path):
    err, text = call(c, "read_file", {"path": path})
    if err:
        return None
    j = json.loads(text)
    return j.get("text") if "text" in j else base64.b64decode(j.get("data", "")).decode("utf-8", "replace")


def guarded(text):
    return [l for l in (text or "").splitlines() if re.match(r"\s*(nvme_write|stick_write|usb_msd_write)\s*=", l, re.I)]


def daemon_pid(c):
    err, text = call(c, "ps", {})
    for line in text.splitlines():
        if f"{SD} serve" in line:
            m = re.search(r"\d+", line)
            if m:
                return int(m.group(0))
    raise SystemExit(f"RED: no settingsd in ps: {text[:1500]}")


def confirmer(c, n):
    """The test confirmer (run as uid 1000 by the full-access client), answering the next `n` questions yes."""
    err, shown = call(c, "run", {"path": "/bin/bitsinstall", "args": ["test-confirmer", "--answers", ",".join(["yes"] * n), "--hold-ms", "3600000"], "timeout_ms": 1500})
    job = re.search(r"\(call (\d+)\)", shown)
    need(job is not None, "the test confirmer keeps running", shown)
    return int(job.group(1))


def main():
    c = connect(240)
    err, text = ucall("access_status", {})
    need(not text.startswith("full access"), "the second key is paired without full access", text)
    config_before = read_file(c, "/boot/BITSOS2/CONFIG.TXT")
    need(config_before is not None, "CONFIG.TXT readable")
    tools = wait_tools(c, True)
    need(sorted(tools) == sorted(TOOLS), "the six settings tools are listed", sorted(tools))
    for name, t in tools.items():
        a = t.get("annotations", {})
        want = SAFETY.get(name, "read")
        need(a.get("owner") == "settingsd" and a.get("safety") == want and a.get("readOnlyHint") == (want == "read"),
             f"{name}: owner settingsd, safety {want}", a)

    keys = ok(c, "settings_list")["keys"]
    need(len(keys) >= 25, f"{len(keys)} keys listed")
    cut = ok(c, "settings_list", {"prefix": "theme", "limit": 2})
    need(len(cut["keys"]) == 2 and cut["more"] > 0, "settings_list limit", cut)
    job = confirmer(c, len(keys) + 8)
    granted_system = None
    for k in keys:
        key = k["key"]
        d = ok(c, "settings_describe", {"key": key})["key"]
        before = ok(c, "settings_get", {"key": key})["value"]
        v = sample(d)
        if v is None:
            need(d["schema"].get("choices") == [before], f"{key}: one choice, it keeps its one value", d)
            continue
        rule = settings_rules.rule(key, d["applier"]["by"])
        if rule:
            err, text = ucall("settings_set", {"key": key, "value": v, "confirmed": True})
            need(err and f"{rule}: " in text and ok(c, "settings_get", {"key": key})["value"] == before, f"{key}: refused to the key without full access after the installer's yes ({rule}), nothing changed", text)
            if rule == "not_desktop":
                err, text = call(c, "settings_set", {"key": key, "value": v, "confirmed": True})
                need(err and "not_desktop: " in text and ok(c, "settings_get", {"key": key})["value"] == before, f"{key}: refused to full access too (not_desktop), nothing changed", text)
            elif rule == "needs_root" and key == "settings.history_keep":
                granted_system = (key, v, before)
            continue
        if leashed(key):
            err, text = call(c, "settings_set", {"key": key, "value": v})
            if err:
                need("not_confirmer" in text and ok(c, "settings_get", {"key": key})["value"] == before, f"{key}: a loosening set is Georg's own yes, refused, nothing changed", text)
                continue
            err, text = call(c, "settings_undo", {"n": 1})
            need(not err or ("not_confirmer" in text and ok(c, "settings_get", {"key": key})["value"] == v), f"{key}: set, and its undo is done or refused as a loosening", text)
            continue
        a = ok(c, "settings_set", {"key": key, "value": v})
        need(a.get("changed") is True and "applied" in a and "restart" in a, f"{key} set: applied {a.get('applied')}", a)
        got = ok(c, "settings_get", {"key": key})["value"]
        need(got == a["new"], f"{key} reads back {got!r}", a)
        h = ok(c, "settings_history", {"n": 1})["entries"][0]
        need(h.get("key") == key and h.get("source") == "mcp", f"{key} journaled from mcp", h)
        u = ok(c, "settings_undo", {"n": 1})
        need(len(u.get("undone", [])) == 1, f"{key} undone", u)
        need(ok(c, "settings_get", {"key": key})["value"] == before, f"{key} back to {before!r}")

    call(c, "stop", {"call": job})
    # W65-2 (wave 64's rule): a program the full-access client starts with `run` sets no AI setting either; only
    # the page „KI“ does.
    err, text = call(c, "run", {"path": "/bin/settings", "args": ["--json", "set", "ai.level", "answer"], "timeout_ms": 30000})
    need('"error":"not_desktop"' in text and "Seite KI" in text and ok(c, "settings_get", {"key": "ai.level"})["value"] != "answer",
         "a program started by full access's run may not set ai.level (not_desktop: only the page KI)", text)
    # MC-10: full access has root's rights for the system settings; one that writes no CONFIG.TXT line.
    need(granted_system is not None, "settings.history_keep is a system setting with a value to set")
    key, v, before = granted_system
    a = ok(c, "settings_set", {"key": key, "value": v})
    need(a.get("changed") is True and ok(c, "settings_get", {"key": key})["value"] == a["new"], f"{key}: full access sets a system setting", a)
    h = ok(c, "settings_history", {"n": 1})["entries"][0]
    need(h.get("key") == key and h.get("source") == "mcp", f"{key} journaled from mcp", h)
    ok(c, "settings_undo", {"n": 1})
    need(ok(c, "settings_get", {"key": key})["value"] == before, f"{key} back to {before!r}")

    config_mid = read_file(c, "/boot/BITSOS2/CONFIG.TXT")
    need(guarded(config_mid) == guarded(config_before), "guarded CONFIG.TXT lines unchanged after every key", config_mid)
    hist = call(c, "settings_history", {"n": 200})[1]
    for key in ["nvme_write", "stick_write", "usb_msd_write", "kernel.nvme_write", "token"]:
        err, text = call(c, "settings_set", {"key": key, "value": True, "confirmed": True})
        need(err and "refused_r8" in text, f"settings_set {key} refused (R8)", text)
    need(call(c, "settings_history", {"n": 200})[1] == hist, "R8 refusals journal nothing")
    config_after = read_file(c, "/boot/BITSOS2/CONFIG.TXT")
    need(config_after == config_mid, "CONFIG.TXT byte-identical after the R8 refusals",
         f"before {config_mid!r} after {config_after!r}")

    # The kernel checks the registered schema (type union for `value`, required args) before settingsd sees it.
    for args in [{"key": "theme.radius", "value": [4]}, {"key": "theme.radius", "value": {"n": 4}}, {"value": 4}]:
        j = rpc(c, "tools/call", {"name": "settings_set", "arguments": args})
        need(j.get("error", {}).get("code") == -32602, f"kernel schema check refuses settings_set {args}", j)
    need(call(c, "settings_history", {"n": 200})[1] == hist, "schema refusals journal nothing")

    err, text = call(c, "settings_set", {"key": "theme.accent", "value": "#ff00aa"})
    need(not err, "theme.accent = #ff00aa (left set for the host check)", text)

    pid = daemon_pid(c)
    err, text = call(c, "kill", {"pid": pid, "signal": "SIGKILL"})
    need(not err, f"settingsd (pid {pid}) killed with SIGKILL", text)
    end = time.time() + 60
    while True:
        t = listed(c)
        pids = {x.get("annotations", {}).get("service_pid") for x in t.values()}
        if len(t) == len(TOOLS) and pid not in pids:
            break
        if time.time() > end:
            raise SystemExit(f"RED: the tools do not come back from init's restarted settingsd: {sorted(pids, key=str)}")
        time.sleep(0.5)
    need(True, f"the killed settingsd's tools are gone, init's new one (service_pid {sorted(pids, key=str)}) lists them")
    need(ok(c, "settings_get", {"key": "theme.accent"})["value"] == "#ff00aa", "tools back after a new start, value kept")
    print("settingsd MCP tools on V2 (QEMU): green")


main()

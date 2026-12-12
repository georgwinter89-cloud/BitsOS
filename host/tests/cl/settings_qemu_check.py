#!/usr/bin/env python3
"""CL-1 on V2 through MCP: settingsd serves on V2, the client sets, applies and undoes every key it may change, R8
switches are refused, kernel keys land in \\BITSOS2\\CONFIG.TXT with the guarded lines untouched, values survive a
kill -9 and init's restart, and without a stick it runs on the fallback. Since INT-W3 settingsd is in the image and
init (pid 1, uid 0) starts it. With the real rights (build rule 11): the uid 1000 client runs through MCP `run`, the
root client through sudo in the console's user shell (typed with send_keys; STB). The AI's settings (ai.*, RV-4) are refused to both,
in both directions: only the desktop's page changes them, and QEMU has no desktop. The system settings (kernel.*,
settings.history_keep, access.*, journal.*; A7) are refused to uid 1000 and set, applied and undone by root.

Usage: settings_qemu_check.py <mcp host port> <token> <settingsd binary> <run dir>
"""
import base64
import http.client
import json
import os
import re
import shlex
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
import settings_rules  # noqa: E402
import sudo_console  # noqa: E402
import mcp_tls  # noqa: E402

PORT, TOKEN, BIN, RUN_DIR = int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]
next_id = 0
SD = "/bin/settingsd"  # in the image since INT-W3; init (pid 1) starts and restarts it
SOCK = "/run/bitsos/settings.sock"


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
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "cl1", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if time.time() > end:
                raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{PORT}: {e}")
            time.sleep(1)


def call(c, name, args=None):
    j = rpc(c, "tools/call", {"name": name, "arguments": args or {}})
    if "error" in j:
        return True, f"rpc error {j['error']}"
    r = j["result"]
    return r["isError"], "\n".join(i.get("text", "") for i in r["content"] if i["type"] == "text")


def run(c, args, timeout_ms=20000):
    err, text = call(c, "run", {"path": SD, "args": args, "timeout_ms": timeout_ms})
    return err, text


def stdout_of(text):
    """The program's stdout from a run answer (the JSON line settings --json printed)."""
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("{") and '"ok"' in line:
            return json.loads(line)
    return None


def ctl(c, *args, sock=SOCK):
    err, text = run(c, ["--socket", sock, "--json", "--source", "qemu-check", *args])
    j = stdout_of(text)
    if j is None:
        raise SystemExit(f"RED: no answer from settings {' '.join(args)}: {text[:800]}")
    return j


def sample(d):
    s, default = d["schema"], d["default"]
    if d["key"] == "ai.providers" or d["key"].startswith("ai.role."):
        return "cltest"  # one provider name (settingsd providers.rs check_value)
    t = s["type"]
    if t == "bool":
        return not default
    if t == "int":
        return s["min"] if default == s["max"] else s["max"]
    if t == "choice":
        other = [x for x in s["choices"] if x != default]
        return other[0] if other else None  # a fixed key (one choice): nothing else may be set
    if t == "color":
        return "#123abc"
    if t == "text":
        return "Test Font"
    if t == "logspec":
        return "warn,net=debug"
    raise SystemExit(f"RED: no sample for {d['key']}")


# Georg's own yes (settingsd leash.rs, vouch.rs): a change that lets an AI see more of his files is refused with
# not_confirmer for this client (uid 1000 through MCP run, neither root nor the compositor); tightening is anyone's.
# This mirrors leash.rs's table for ctxd's keys, so the scenario proves the guard instead of impersonating Georg.
# (The assistant's own keys, ai.*, are the desktop page's alone, the system settings root's: settings_rules, the
# reference's rules, not settingsd's copy of them.)
CONTEXT = {"context.roots": "gains", "context.private_roots": "loses", "context.excludes": "loses",
           "context.claude.snippet_chars": "grows", "context.claude.allow_forget": "on", "context.enabled": "on"}
LEASH_RS = "user/services/settingsd/src/leash.rs"
settings_rules.check_rules_rs()


def tables_match_leash_rs():
    """CONTEXT is a copy of leash.rs's: red as soon as it changes, before the boot. This also keeps the ctxd branch
    honest, which this boot cannot reach (no /data: ctxd registers no context.* keys)."""
    src = open(LEASH_RS, encoding="utf-8").read()
    ctx = dict(re.findall(r'\("(context\.[a-z_.]+)", Loose::(\w+)\)', src))
    need({k: v.lower() for k, v in ctx.items()} == CONTEXT, f"CONTEXT equals {LEASH_RS}'s", ctx)


def entries(v):
    return [e.strip() for e in re.split(r"[;\n]", v) if e.strip()] if isinstance(v, str) else []


def overlap(a, b):
    a, b = a.rstrip("/").split("/"), b.rstrip("/").split("/")
    n = min(len(a), len(b))
    return a[:n] == b[:n]


def loosens(key, old, new, roots):
    """leash.rs loosens_beside for ctxd's keys; roots: context.roots's value now."""
    how = CONTEXT.get(key)
    if how == "gains":
        return any(e not in entries(old) for e in entries(new))
    if how == "loses":
        lost = [e for e in entries(old) if e not in entries(new)]
        if key != "context.private_roots":
            return bool(lost)
        return any(any(overlap(r, e) for r in entries(roots)) for e in lost)
    if how == "grows":
        return isinstance(new, int) and not isinstance(new, bool) and (new > old if isinstance(old, int) else new > 0)
    if how == "on":
        return old is not True and new is True
    return False


def tighter(d):
    """A value other than the default that allows less (None: the default is already the tightest)."""
    k, s, default = d["key"], d["schema"], d["default"]
    how = CONTEXT.get(k)
    if how == "on":
        return False if default is True else None
    if how == "grows":
        return s["min"] if default > s["min"] else None
    if how == "gains":
        e = entries(default)
        return ";".join(e[1:]) if e else None
    if how == "loses":
        return ";".join(entries(default) + ["/tmp/cl20-tighter"])
    raise SystemExit(f"RED: no tighter value for {k}")


def read_file(c, path):
    err, text = call(c, "read_file", {"path": path})
    if err:
        return None
    j = json.loads(text)
    return j.get("text") if "text" in j else base64.b64decode(j.get("data", "")).decode("utf-8", "replace")


def guarded(text):
    return [l for l in (text or "").splitlines() if re.match(r"\s*(nvme_write|stick_write|usb_msd_write)\s*=", l, re.I)]


ROOT_RUNS = [0]


def root_ctl(c, *args):
    """settings as root through sudo (STB): typed into the console's user shell as `sudo -k -S` with the scenarios'
    password on its input, as the settings pages' root helper does; the answer goes to a file read back with
    read_file."""
    ROOT_RUNS[0] += 1
    out = f"/tmp/cl20-root-{ROOT_RUNS[0]}.json"
    cmd = " ".join(shlex.quote(a) for a in ["sudo", "-k", "-S", "-p", "", SD, "--socket", SOCK, "--json", "--source", "qemu-root", *args])
    line = f"echo {shlex.quote(sudo_console.PASSWORD)} | {cmd} > {out} 2>&1\n"
    err, text = call(c, "send_keys", {"text": line})
    if err:
        raise SystemExit(f"RED: send_keys to the console: {text[:400]}")
    end = time.time() + 30
    while time.time() < end:
        t = read_file(c, out)
        for l in (t or "").splitlines():
            if l.strip().startswith("{") and '"ok"' in l:
                return json.loads(l)
        time.sleep(0.5)
    raise SystemExit(f"RED: no answer from root's settings {' '.join(args)} on the console ({out}: {read_file(c, out)!r})")


def root_shell(c):
    """STB: the console's shell is Georg's user (uid 1000, HOME /data/home/1000) after the first start's answer;
    root's settings go through sudo (`root_ctl`)."""
    sudo_console.first_start(lambda: call(c, "screen", {"format": "text"})[1], lambda t: call(c, "send_keys", {"text": t + "\n"}))
    end = time.time() + 90
    while True:
        call(c, "send_keys", {"text": "echo $(id -u) $HOME > /tmp/cl20-id\n"})
        time.sleep(1)
        got = (read_file(c, "/tmp/cl20-id") or "").strip()
        if got == "1000 /data/home/1000":
            print("ok: the console's shell is the user's (uid 1000), root comes through sudo")
            return
        if time.time() > end:
            raise SystemExit(f"RED: the console's shell is not the user's: {got!r}")


def start(c, extra=()):
    err, text = run(c, ["serve", *extra], timeout_ms=1500)
    m = re.search(r"\(call (\d+)\)", text)
    need(m is not None, f"settingsd {' '.join(extra) or ''} keeps running", text)
    return int(m.group(1))


def daemon_pid(c):
    err, text = call(c, "ps", {})
    for line in text.splitlines():
        if f"{SD} serve" in line and "--socket" not in line:
            m = re.search(r"\d+", line)
            if m:
                return int(m.group(0))
    raise SystemExit(f"RED: no settingsd in ps: {text[:1500]}")


def wait_daemon(c):
    end = time.time() + 60
    while True:
        err, text = run(c, ["--socket", SOCK, "--json", "status"])
        j = stdout_of(text)
        if j is not None:
            return j
        if time.time() > end:
            raise SystemExit(f"RED: settingsd does not answer on {SOCK}: {text[:1500]}")
        time.sleep(1)


def wait_stick(c):
    """init's settingsd may start while the stick is still read-only (FS-7's verdict): its resync moves it there."""
    end = time.time() + 90
    while True:
        st = wait_daemon(c)
        if st.get("place") == "stick" or time.time() > end:
            return st
        time.sleep(2)


def main():
    tables_match_leash_rs()
    c = connect(240)
    config_before = read_file(c, "/boot/BITSOS2/CONFIG.TXT")
    need(config_before is not None, "CONFIG.TXT readable")

    first = daemon_pid(c)
    print(f"ok: init started settingsd (pid {first})")
    st = wait_stick(c)
    need(st.get("place") == "stick", "settingsd stores on the stick (\\BITSOS2\\settings)", st)

    keys = ctl(c, "list")["keys"]
    need(len(keys) >= 25, f"{len(keys)} keys listed")
    # CL-8: the kernel's log level is a choice with German names (the settings page shows pills, not a field).
    ls = ctl(c, "describe", "kernel.loglevel")["key"]["schema"]
    need(ls.get("type") == "choice" and ls.get("choices") == ["error", "warn", "info", "debug", "trace"]
         and len(ls.get("choices_de", [])) == 5, "kernel.loglevel is a choice of five levels with German names", ls)
    root_shell(c)
    user = lambda *a: ctl(c, *a)
    root = lambda *a: root_ctl(c, *a)
    changes = fixed = 0
    refused, desk, system, perm, secret = [], [], [], [], []
    for k in keys:
        d = ctl(c, "describe", k["key"])["key"]
        roots = lambda: ctl(c, "get", "context.roots").get("value", "")
        v = sample(d)
        rule = settings_rules.rule(d["key"], d["applier"]["by"])
        if rule == "not_desktop":
            # RV-4: neither this uid 1000 program nor root changes the AI's settings, in either direction.
            for who, run_ctl in [("uid 1000", user), ("root", root)]:
                tries = [("set", d["key"], json.dumps(d["default"]) if not isinstance(d["default"], str) else d["default"]), ("reset", d["key"])]
                if v is not None:
                    tries.insert(0, ("set", d["key"], v if isinstance(v, str) else json.dumps(v)))
                for t in tries:
                    a = run_ctl(*t)
                    if a.get("error") != "not_desktop" or "Seite KI" not in a.get("message", ""):
                        raise SystemExit(f"RED: {who}: {' '.join(t)} must be not_desktop: {a}")
            g = ctl(c, "get", d["key"])
            if g.get("value") != d["default"]:
                raise SystemExit(f"RED: {d['key']} changed: {g}")
            desk.append(d["key"])
            continue
        if d.get("safety") == "secret":
            # A stored key (wave 70: fritzd's fritz.password) is changed only by its owner's program or by Georg's
            # own confirmed change (settingsd owners.rs check_secret_write): neither uid 1000 nor root here.
            for who, run_ctl in [("uid 1000", user), ("root", root)]:
                for t in [("set", d["key"], "cl20-not-the-owner"), ("reset", d["key"])]:
                    a = run_ctl(*t)
                    if a.get("error") != "not_owner" or "gespeicherten Schlüssel" not in a.get("message", ""):
                        raise SystemExit(f"RED: {who}: {' '.join(t)} of a stored key must be not_owner: {a}")
            secret.append(d["key"])
            continue
        given = d["default"] if v is None else v
        shown = given if isinstance(given, str) else json.dumps(given)
        by = user
        if rule == "needs_root":
            # A7: a system setting is root's, and so is every key that writes the kernel's files; this uid 1000
            # program is refused, and so is its undo below.
            for t in [("set", d["key"], shown), ("reset", d["key"])]:
                a = user(*t)
                if a.get("error") != "needs_root" or "nur root" not in a.get("message", ""):
                    raise SystemExit(f"RED: uid 1000: {' '.join(t)} must be needs_root: {a}")
            by = root
            system.append(d["key"])
        elif rule == "desk_or_root":
            # PM-3: a program's rules (permd's perm.* keys, perm._foreign among them) are Georg's own input on the
            # desktop or root's; this uid 1000 program is refused.
            for t in [("set", d["key"], shown), ("reset", d["key"])]:
                a = user(*t)
                if a.get("error") != "desk_or_root" or "oder root" not in a.get("message", ""):
                    raise SystemExit(f"RED: uid 1000: {' '.join(t)} must be desk_or_root: {a}")
            by = root
            perm.append(d["key"])
        if v is None:
            a = by("set", d["key"], d["default"])
            b = by("set", d["key"], "cl20-not-a-choice")
            g = ctl(c, "get", d["key"])
            if not a.get("ok") or b.get("error") != "bad_value" or g.get("value") != d["default"]:
                raise SystemExit(f"RED: fixed key {d['key']} takes only {d['default']}: {a} / {b} / {g}")
            fixed += 1
            continue
        a = by("set", d["key"], shown)
        if CONTEXT.get(d["key"]) and loosens(d["key"], d["default"], v, roots()):
            g = ctl(c, "get", d["key"])
            if a.get("error") != "not_confirmer" or g.get("value") != d["default"]:
                raise SystemExit(f"RED: set {d['key']}={v} loosens and needs Georg's own yes: {a} / {g}")
            refused.append(d["key"])
            v = tighter(d)
            if v is None:
                continue
            if loosens(d["key"], d["default"], v, roots()):
                raise SystemExit(f"RED: the check's tighter value for {d['key']} loosens: {v}")
            a = by("set", d["key"], v if isinstance(v, str) else json.dumps(v))
        want = v
        if not (a.get("ok") and a.get("new") == want and a.get("stored") == "stick"):
            raise SystemExit(f"RED: set {d['key']}={v}: {a}")
        changes += 1
        g = ctl(c, "get", d["key"])
        if g.get("value") != want:
            raise SystemExit(f"RED: get {d['key']} after set: {g}")
        if d["applier"]["by"] == "kernel":
            cfg = read_file(c, "/boot/BITSOS2/CONFIG.TXT")
            # Value::show: a bool is on/off in CONFIG.TXT (kernel.preload.enabled), not Python's True/False.
            shown = ("on" if v else "off") if isinstance(v, bool) else v
            line = f"{d['applier']['config']}={shown}"
            if line not in (cfg or "").splitlines():
                raise SystemExit(f"RED: {line} not in CONFIG.TXT: {cfg}")
        if rule in ("needs_root", "desk_or_root"):
            u = user("undo")
            if u.get("error") != rule or ctl(c, "get", d["key"]).get("value") != want:
                raise SystemExit(f"RED: uid 1000 undid root's {d['key']}: {u}")
        u = by("undo")
        g = ctl(c, "get", d["key"])
        if CONTEXT.get(d["key"]) and loosens(d["key"], v, d["default"], roots()):
            # An undo that loosens is a change like any other: refused, the tighter value stays.
            if u.get("error") != "not_confirmer" or g.get("value") != v:
                raise SystemExit(f"RED: undo {d['key']} loosens and needs Georg's own yes: {u} / {g}")
            refused.append(d["key"])
            continue
        if not u.get("ok") or g.get("value") != d["default"]:
            raise SystemExit(f"RED: undo {d['key']}: {u} / {g}")
        changes += 1
    need("ai.level" in desk and "ai.local_only" in desk, f"{len(desk)} AI settings refused to uid 1000 and to root (not_desktop): {' '.join(desk)}")
    need("kernel.loglevel" in system and "settings.history_keep" in system,
         f"{len(system)} system settings refused to uid 1000 (needs_root) and set, applied and undone by root: {' '.join(system)}")
    print(f"ok: {len(perm)} program rules refused to uid 1000 (desk_or_root) and set by root: {' '.join(perm)}")
    print(f"ok: {len(secret)} stored keys refused to uid 1000 and root (not_owner): {' '.join(secret)}")
    print(f"ok: {len(refused)} loosening changes of ctxd's keys refused (not_confirmer): {' '.join(refused)}")
    ctx = [k["key"] for k in keys if k["key"] in CONTEXT]
    # This boot has no /data, so ctxd registers none: its branch is the tables' tie to leash.rs and leash.rs's unit
    # tests (the_context_services_privacy_only_georg_loosens). Should ctxd register them here one day, they run above.
    print(f"ok: ctxd's privacy keys in this boot: {len(ctx)} {' '.join(ctx)}".rstrip())
    print(f"ok: set/apply/undo for all {len(keys)} keys ({fixed} fixed keys keep their one value)")
    config_after = read_file(c, "/boot/BITSOS2/CONFIG.TXT")
    need(guarded(config_after) == guarded(config_before), "guarded CONFIG.TXT lines byte-identical", (config_before, config_after))

    for k in ["nvme_write", "stick_write", "usb_msd_write", "kernel.nvme_write"]:
        a = ctl(c, "set", k, "on")
        if a.get("error") != "refused_r8":
            raise SystemExit(f"RED: {k} not refused: {a}")
    print("ok: R8 switches refused")

    a = ctl(c, "set", "theme.accent", "#ff00aa")
    need(a.get("ok"), "theme.accent set for the restart", a)
    pid = daemon_pid(c)
    err, text = call(c, "kill", {"pid": pid, "signal": "SIGKILL"})
    need(not err, f"settingsd (pid {pid}) killed with SIGKILL", text)
    end = time.time() + 60
    while True:
        try:
            again = daemon_pid(c)
        except SystemExit:
            again = pid
        if again != pid:
            break
        if time.time() > end:
            raise SystemExit("RED: init did not restart settingsd within 60 s")
        time.sleep(1)
    print(f"ok: init restarted settingsd (pid {again})")
    wait_daemon(c)
    need(ctl(c, "get", "theme.accent").get("value") == "#ff00aa", "value survives a restart")
    h = ctl(c, "history", "500")
    need(len(h["entries"]) >= changes + 1, f"journal kept {len(h['entries'])} entries ({changes} changes and undos, the accent)")
    # CL-S CR 4 (INT-CL3T): settingsd's folder is not the file tools' to read (provider keys lie there in
    # clear); 20-settingsd-qemu.sh reads theme.toml from the image once the guest is down.
    err, text = call(c, "read_file", {"path": "/boot/BITSOS2/settings/theme.toml"})
    need(err and "Refused" in text and "settings_get" in text and "#ff00aa" not in text, "the file tools do not read settingsd's folder", text)
    err, text = call(c, "list_dir", {"path": "/boot/BITSOS2/settings"})
    need(err and "Refused" in text, "... nor list it", text)

    fb = start(c, ["--stick", "/nonexistent", "--fallback", "/tmp/clfb/fb", "--socket", "/tmp/clfb/fb.sock"])
    st = ctl(c, "status", sock="/tmp/clfb/fb.sock")
    need(st.get("place") == "fallback", "without a stick: fallback", st)
    a = ctl(c, "set", "theme.radius", "3", sock="/tmp/clfb/fb.sock")
    need(a.get("stored") == "fallback", "a change on the fallback is kept there", a)
    need("theme.radius" in (read_file(c, "/tmp/clfb/fb/PENDING") or ""), "PENDING lists it for the resync")
    call(c, "run", {"stop": {"call": fb}})
    print("settingsd on V2: green")


if __name__ == "__main__":
    main()

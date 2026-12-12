#!/usr/bin/env python3
"""PM-3 on V2 through MCP (QEMU hostfwd) and QEMU's USB keyboard (QMP): permd's rules per program.

1. install: the package `pmprobe` goes into /apps as root (a script typed into the root console); permd registers
   perm.pmprobe.{microphone,camera,screen_capture,rules} and hands its rules to the kernel (its id >= 100).
2. ask: `probe mic`, started from BitsOS's shell, opens the microphone: the text console asks „Pmprobe möchte auf
   das Mikrofon zugreifen“. The code typed by MCP send_keys (injected) answers nothing; the USB keyboard's 2
   (immer) and the code allow it: the probe got the microphone, perm.pmprobe.microphone is allow (root's change in
   the journal). The next open is not asked.
3. round trip: root's `settings undo` takes the answer back (the key is ask again); the next open asks again and
   a real Esc refuses it (its own answer in permd's log, not the deadline; EACCES, nothing kept).
4. rules: root sets perm.pmprobe.rules to deny a path and the audio device: the probe is refused both with
   EACCES (the kernel's refusal, as a Linux LSM's), a control path stays readable, BitsOS's own program (MCP run)
   still reads the denied path.
5. removal: `bitspkg remove pmprobe` takes the keys and the kernel's rules along (settings, MCP `permissions`).

Usage: pm_permd_check.py <host port> <token> <qmp socket> <serial log> <pkg.tar> <qmp_type.py>
Exit status 0 = green; every step prints a line."""
import base64
import http.client
import json
import os
import re
import subprocess
import sys
import threading
import time
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
import mcp_tls  # noqa: E402

PORT, TOKEN, QMP, LOG, TAR, TYPE = int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5], sys.argv[6]
W = "/tmp/pm"
BB = "/bin/busybox"
PROBE = "/apps/pmprobe/current/bin/probe"
next_id = 0


def red(what, detail=""):
    tail = "\n".join(l for l in serial().splitlines() if "permd" in l or "BitsOS fragt" in l or "pm20" in l)[-3000:]
    raise SystemExit(f"RED: {what}\n{detail[:3000]}\n--- serial (permd) ---\n{tail}")


def ok(what):
    print(f"ok: {what}", flush=True)


def serial():
    with open(LOG, "rb") as f:
        return f.read().decode("utf-8", "replace")


def wait_serial(pattern, what, seconds=60, after=0):
    end = time.time() + seconds
    while time.time() < end:
        m = list(re.finditer(pattern, serial()[after:]))
        if m:
            return m[-1]
        time.sleep(0.5)
    red(f"{what}: no /{pattern}/ in the serial log")


def rpc(c, method, params=None):
    global next_id
    next_id += 1
    c.request("POST", "/mcp", json.dumps({"jsonrpc": "2.0", "id": next_id, "method": method, "params": params or {}}),
              {"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"})
    r = c.getresponse()
    j = json.loads(r.read() or b"null")
    if r.status != 200 or not j or "result" not in j:
        raise ValueError(f"{method}: HTTP {r.status} {j}")
    return j["result"]


def connect(wait_s=0):
    end = time.time() + wait_s
    while True:
        try:
            c = mcp_tls.Qemu("127.0.0.1", PORT, timeout=120)
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "pm3", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if time.time() > end:
                red(f"no MCP answer on 127.0.0.1:{PORT}: {e}")
            time.sleep(1)


def call(c, name, args):
    r = rpc(c, "tools/call", {"name": name, "arguments": args})
    return r["isError"], "\n".join(i.get("text", "") for i in r["content"] if i["type"] == "text")


def put(c, path, data):
    step = 96 * 1024
    for off in range(0, max(len(data), 1), step):
        err, t = call(c, "write_file", {"path": path, "data": base64.b64encode(data[off:off + step]).decode(), "offset": off})
        if err:
            red(f"write_file {path} at {off}", t)


def run(c, argv, timeout_ms=60000):
    """stdout of a program run over MCP (uid 1000, BitsOS's own program id), or None."""
    err, t = call(c, "run", {"path": argv[0], "args": argv[1:], "timeout_ms": timeout_ms, "kill_after_ms": timeout_ms})
    if err or "\n--- stdout (" not in t:
        return None
    return t.split("\n--- stdout (", 1)[1].split(") ---", 1)[1].split("\n--- stderr (", 1)[0]


def probe(c, *args):
    """The probe as the package: BitsOS's shell executes the package's file (the exec rule gives the id)."""
    return run(c, [BB, "sh", "-c", f"exec {PROBE} " + " ".join(args)]) or ""


def probe_async(*args):
    out = {}

    def go():
        out["text"] = probe(connect(10), *args)

    t = threading.Thread(target=go)
    t.start()
    return t, out


def typed(text):
    subprocess.run([sys.executable, "-I", TYPE, QMP, text], check=True)


def as_root(n, script):
    """`script` run by root at the console (typed `sh /tmp/pm/rN`); its kmsg line says its exit status."""
    c = connect(10)
    put(c, f"{W}/r{n}", (script + f'\necho "pm20 r{n} exit $?" > /dev/kmsg\n').encode())
    before = len(serial())
    # A first Enter ends whatever an injected key left on the shell's line.
    typed(f"\nsh {W}/r{n}\n")
    m = wait_serial(rf"pm20 r{n} exit (\d+)", f"root script {n}", 120, before)
    if m.group(1) != "0":
        err, out = call(c, "read_file", {"path": f"{W}/r{n}.out", "encoding": "text"})
        red(f"root script {n} ended with {m.group(1)}", out)
    return before


def get(c, key):
    """The key's value (None: no such key)."""
    err, t = call(c, "settings_get", {"key": key})
    return None if err else json.loads(t).get("value")


def code():
    m = re.findall(r"tippe den Code  ([A-Z ]+?)  \(", serial())
    return m[-1].replace(" ", "").lower() if m else ""


def asks():
    return len(re.findall(r"BitsOS fragt \(Frage", serial()))


DENIED = "Permission denied"


def refused_by_rule(text, what):
    """The probe's line for `what` was refused with EACCES (busybox says Permission denied), not another error."""
    t = text.strip()
    return t.startswith(f"{what} refused: ") and DENIED in t


def main():
    c = connect(300)
    wait_serial(r"permd: serving: asks from /dev/bitsos/permd", "permd serves", 240)
    wait_serial(r"permd: the default for foreign programs is in the kernel: ask device microphone; ask device camera; ask device screen_capture", "the default set")
    # STB: the console starts as the user; the first start's answer, then root's shell through Alt+Up and sudo.
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(TYPE)), "..", "lib"))
    import sudo_console  # noqa: E402  (host/tests/lib)
    sudo_console.to_root_at(sudo_console.qmp_type_module().connect(QMP), LOG)
    ok("permd serves; the default for foreign programs asks for the microphone, the camera and the screen")

    # 1. install as root
    run(c, [BB, "mkdir", "-p", f"{W}/secret", f"{W}/open"])
    put(c, f"{W}/secret/x", b"secret\n")
    put(c, f"{W}/open/x", b"open\n")
    with open(TAR, "rb") as f:
        put(c, f"{W}/pkg.tar", f.read())
    as_root(1, f"cd {W} && tar -xf pkg.tar && bitspkg install {W}/pkg > {W}/r1.out 2>&1")
    m = wait_serial(r"permd: rules of pmprobe \(program (\d+)\) handed to the kernel: ask device microphone; ask device camera; ask device screen_capture", "permd took the new package")
    pid = int(m.group(1))
    if pid < 100:
        red(f"pmprobe got program id {pid}, one of BitsOS's own")
    for w in ["microphone", "camera", "screen_capture", "rules"]:
        if get(c, f"perm.pmprobe.{w}") is None:
            red(f"perm.pmprobe.{w} is not registered")
    ok(f"install: pmprobe is program {pid}; its keys perm.pmprobe.* and its rules are there")

    # 2. the microphone question: injected refused, the real keyboard answers „immer“
    n = asks()
    t, out = probe_async("mic")
    wait_serial(r"Pmprobe möchte auf das Mikrofon zugreifen", "the question on the console", 30)
    wait_serial(r"permd: dialog \d+: no confirmer connected: asking at the text console", "permd asks at the console", 10)
    if asks() <= n:
        red("no new console dialog")
    time.sleep(2.5)
    k = code()
    if len(k) != 4:
        red(f"no code on the dialog: {k!r}")
    at = len(serial())
    err, txt = call(connect(10), "send_keys", {"text": "2" + k})
    if err:
        red("send_keys", txt)
    wait_serial(r"permd: dialog \d+: injected key \d+ at the text console ignored", "the injected code reached the dialog and was ignored", 10, at)
    time.sleep(2)
    if not t.is_alive():
        red("the code injected by MCP send_keys answered the question", out.get("text", ""))
    ok("the code typed by MCP send_keys (injected) answered nothing")
    typed("2")
    time.sleep(2.3)
    typed(code())
    t.join(60)
    if t.is_alive() or "mic opened" not in out.get("text", ""):
        red("the real keyboard's „immer“ did not open the microphone", out.get("text", ""))
    wait_serial(r"permd: ask \d+: pmprobe device microphone /dev/snd/pcmC0D0c: always \(physical\)", "the answer in the journal")
    v = get(c, "perm.pmprobe.microphone")
    if v != "allow":
        red("perm.pmprobe.microphone after „immer“", str(v))
    n = asks()
    if "mic opened" not in probe(c, "mic") or asks() != n:
        red("asked again after „immer“")
    err, h = call(c, "settings_history", {"n": 5, "prefix": "perm.pmprobe"})
    if err or "perm.pmprobe.microphone" not in h:
        red("the answer is not in the settings journal", h)
    ok("the USB keyboard's 2 and the code: the microphone opened, perm.pmprobe.microphone = allow (journal), not asked again")

    # 3. the round trip: root's undo, asked again, a real Esc refuses
    at = as_root(2, f"settings undo > {W}/r2.out 2>&1")
    v = get(c, "perm.pmprobe.microphone")
    if v != "ask":
        red("perm.pmprobe.microphone after the undo", str(v))
    wait_serial(r"permd: rules of pmprobe \(program \d+\) handed to the kernel: ask device microphone", "the undo reached the kernel", 30, at)
    t, out = probe_async("mic")
    before = asks()
    end = time.time() + 30
    while asks() <= before and time.time() < end:
        time.sleep(0.5)
    if asks() <= before:
        red("not asked again after the undo")
    time.sleep(1)
    at = len(serial())
    typed("\x1b")
    wait_serial(r"permd: ask \d+: pmprobe device microphone \S+: refused \(physical\)", "Esc answered the question (not its deadline)", 20, at)
    t.join(60)
    if not refused_by_rule(out.get("text", ""), "mic"):
        red("Esc did not refuse with EACCES", out.get("text", ""))
    v = get(c, "perm.pmprobe.microphone")
    if v != "ask":
        red("Esc kept something", str(v))
    ok("root's undo took „immer“ back; asked again; a real Esc refused it and kept nothing")

    # 4. a denied path and a denied device by permd's rule (first without it: both open)
    if (probe(c, "read", f"{W}/secret/x").strip(), probe(c, "audio").strip()) != ("read ok", "audio opened"):
        red("the package's path and audio device before the rule")
    as_root(3, f'settings set perm.pmprobe.rules "deny path rwc {W}/secret; deny device audio" > {W}/r3.out 2>&1')
    wait_serial(r"permd: rules of pmprobe \(program \d+\) handed to the kernel: .*deny path rwc /tmp/pm/secret; deny device audio", "the rules reached the kernel")
    got = (probe(c, "read", f"{W}/secret/x"), probe(c, "read", f"{W}/open/x").strip(), probe(c, "audio"))
    if not refused_by_rule(got[0], "read") or got[1] != "read ok" or not refused_by_rule(got[2], "audio"):
        red(f"the package's accesses under the rules (the refusals with {DENIED}): {got}")
    own = run(c, [BB, "cat", f"{W}/secret/x"])
    if own is None or "secret" not in own:
        red("BitsOS's own program was refused the path", str(own))
    ok("permd's rule denies the package a path and the audio device; BitsOS's own program reads the path")

    # 5. removal takes keys and rules along
    # `--settings none`: the package has no settings keys, and the console's /bin/bitspkg may not unregister under
    # the owner name bitspkgd's start bound (another lane's change request); the rules hook (permd) runs all the same.
    as_root(4, f"bitspkg --settings none remove pmprobe > {W}/r4.out 2>&1")
    err, l = call(c, "settings_list", {"prefix": "perm.pmprobe"})
    if "perm.pmprobe." in l:
        red("keys left after the removal", l)
    err, p = call(c, "permissions", {})
    if err or "pmprobe" in p or "rules of programs not installed: none" not in p:
        red("rules left after the removal (MCP permissions)", p)
    # The kernel log writes the line's quotes as \".
    wait_serial(r'permd: control: pid \d+: \{\W*op\W*forget\W*name\W*pmprobe\W*keep\W*false\} -> \{\W*ok\W*true\}', "bitspkg asked permd to forget")

    ok("bitspkg remove: no perm.pmprobe.* key and no rule of pmprobe left")


main()

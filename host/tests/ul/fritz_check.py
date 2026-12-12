#!/usr/bin/env python3
"""Wave 70 (FZ): fritzd on BitsOS against the fake box, driven over MCP and QMP (our own QEMU only, in the scenario's
own network namespace).

Usage: fritz_check.py <mcp port> <token> <serial log> <qmp socket> <the fake box's calls.log>
1. init started fritzd as uid 1000 and fritzd registered its settings.
2. As root at the console: fritz.user, the secret fritz.password (only fritzd reads it in clear) and fritz.tv.
3. `fritzd ask` (MCP's run, uid 1000, so the socket's peer rule lets it in): the watch's state turns to the box's
   truth; block and free reach the box and come back read; a free time of 6 s ends in a block by itself.
4. A free time of an hour, then `poweroff` typed on the keyboard: fritzd's SIGTERM block reaches the box before
   QEMU ends (the shell script checks the box's last change and fritzd's event)."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from mcp_scenario import Session, need  # noqa: E402
import sudo_console  # noqa: E402

PORT, TOKEN, LOG, QMP, CALLS = int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5]
TV, TV_IP = "AA:BB:CC:00:11:22", "192.168.100.30"
BLOCK, FREE = f"DisallowWANAccessByIP {TV_IP} 1", f"DisallowWANAccessByIP {TV_IP} 0"
S = None


def changes():
    """The changes the box got, in their order (polls in between are left out)."""
    return [c for c in calls() if c.startswith("DisallowWANAccessByIP")]


def serial():
    with open(LOG, "rb") as f:
        return f.read().decode("utf-8", "replace")


def calls():
    try:
        with open(CALLS) as f:
            return f.read().splitlines()
    except FileNotFoundError:
        return []


def ask(req):
    """(exit code, the answer's JSON) of `fritzd ask REQ` as uid 1000."""
    code, out, err = S.run("/bin/fritzd", ["ask", json.dumps(req)], 30000)
    try:
        return code, json.loads(out.strip().splitlines()[-1])
    except (ValueError, IndexError):
        raise SystemExit(f"RED: fritzd ask {req}: no JSON answer (exit {code})\n{out}\n{err}")


def state():
    code, j = ask({"op": "watch"})
    need(code == 0 and "state" in j, "the watch answers with a state line", j)
    return j["state"]


def wait_state(cond, what, timeout=120):
    end = time.time() + timeout
    s = None
    while time.time() < end:
        s = state()
        if cond(s):
            print(f"ok: {what}", flush=True)
            return s
        time.sleep(2)
    raise SystemExit(f"RED: {what}: the state stays {s}")


def guest_now():
    code, out, err = S.run("/bin/date", ["+%s"], 10000)
    need(code == 0 and out.strip().isdigit(), "the guest's clock reads", out + err)
    return int(out.strip())


def screen():
    return S.tool("screen", {"format": "text"})


def type_line(t):
    S.tool("send_keys", {"text": t + "\n"})


def main():
    global S
    S = Session(PORT, TOKEN, "ul-fritz", 300, 90)
    end = time.time() + 120
    while "started the FRITZ!Box service /bin/fritzd as uid 1000" not in serial() and time.time() < end:
        time.sleep(1)
    need("started the FRITZ!Box service /bin/fritzd as uid 1000" in serial(), "init started fritzd as uid 1000")
    end = time.time() + 60
    while S.run("/bin/settings", ["describe", "fritz.password"], 10000)[0] != 0 and time.time() < end:
        time.sleep(1)
    code, out, err = S.run("/bin/settings", ["describe", "fritz.password"], 10000)
    need(code == 0 and "secret" in out, "fritzd registered its settings, the password as a secret", out + err)
    s = state()
    need(s["set_up"] is False and s["blocked"] is None, "before its settings fritzd is not set up", s)
    need(calls() == [], "and it asked the box nothing (R9)", calls())

    sudo_console.to_root(screen, type_line, lambda: S.tool("send_keys", {"keys": ["alt+up"]}))
    for k, v, extra in [("fritz.user", "bitsos", ""), ("fritz.password", "w70-geheim", " --confirm"), ("fritz.tv", TV, "")]:
        rc = sudo_console.answer(screen, type_line, f"settings set {k} {v}{extra}", "FZ")
        need(rc == "0", f"root set {k} at the console", screen()[-1500:])
    type_line("clear")

    s = wait_state(lambda s: s["set_up"] and s["blocked"] is False and s["error"] is None, "fritzd reads the box with its secret: the TV is free")
    need(s["tv"] and s["tv"]["mac"] == TV and s["tv"]["ip"] == TV_IP, "the TV found by its MAC", s)

    code, j = ask({"op": "block"})
    need(code == 0 and j.get("ok") and j["state"]["blocked"] is True, "block answers with the read-back state", j)
    c = calls()
    need(BLOCK in c and c[c.index(BLOCK) + 1] == f"GetWANAccessByIP {TV_IP}", "the box got the block and was read back", c[-6:])

    now = guest_now()
    code, j = ask({"op": "free", "until": now + 6})
    need(code == 0 and j.get("ok") and j["state"]["blocked"] is False and j["state"]["until"] == now + 6, "a free time of 6 s", j)
    need(changes()[-1] == FREE, "the box got the free", changes()[-4:])
    blocks = calls().count(BLOCK)
    end = time.time() + 120
    while calls().count(BLOCK) == blocks and time.time() < end:
        time.sleep(1)
    need(calls().count(BLOCK) > blocks, "the free time ended in a block at the box", calls()[-6:])
    wait_state(lambda s: s["blocked"] is True and s["until"] is None and s["error"] is None, "the state says blocked again", 30)

    code, j = ask({"op": "free", "until": guest_now() + 3600})
    need(code == 0 and j.get("ok") and j["state"]["blocked"] is False, "a free time of an hour", j)
    need(changes()[-1] == FREE, "the box got the free", changes()[-4:])
    qmp = sudo_console.qmp_type_module()
    cmd = qmp.connect(QMP)
    qmp.type_text(cmd, "poweroff\n")
    end = time.time() + 120
    gone = False
    while time.time() < end and not gone:
        try:
            cmd("query-status")
            time.sleep(0.5)
        except (OSError, ValueError, SystemExit):
            gone = True
    need(gone, "QEMU ended after poweroff typed on the keyboard")
    c = changes()
    need(c[-1] == BLOCK, "fritzd's SIGTERM block reached the box before the end", c[-4:])
    print("ul fritz: the check is green")


main()

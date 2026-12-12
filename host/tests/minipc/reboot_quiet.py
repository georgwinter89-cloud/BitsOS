#!/usr/bin/env python3
"""rb/60's 5 s of quiet storage before a restart, on the real Mini-PC (Georg 28.11.2026: QEMU checks only that the
storage stop runs, names every layer and says why one was not idle; whether it ends quiet within its budget is judged
on the machine, in a run without a screen: this script, which the desk runs over MCP).

THIS SCRIPT RESTARTS THE MINI-PC. A restart runs only with Georg's OK while he sits at the machine (the desk's rule);
the desk says so with --restart-now, and without it nothing is asked of the machine.

Usage: reboot_quiet.py <host[:port]> --restart-now [--tls DIR|auto] [--token-file F] [--out DIR]
The storage stop's lines reach no disk (they come after the journal's last write): the console mirror carries them.
So CONFIG.TXT must send the console to this machine (a `mirror=<this machine>:<port>` line, Georg's key; nothing here
writes CONFIG), where V1's listener (console-listen.mjs, BITSOS_LISTENER as rb/30 and rb/60 take it) writes them to
<out>/listener.txt. The log level goes to info for the restart (the quiet stop's line is Info) through settingsd and
back to the machine's own value once it answers again (ktests.py's helpers).
Green: `block shutdown.done why=mcp-reboot ... quiet=true` with ms within budget_ms, and the machine answers again.
Exit 0 = green."""
import os
import re
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ktests  # noqa: E402
import mp  # noqa: E402
from mp import need  # noqa: E402

LISTENER = os.environ.get("BITSOS_LISTENER", os.path.expanduser("~/BitsOS/BitsOS-Plattform/console-listen.mjs"))
LEVEL = "info"
# The waits end on progress (the listener's file growing, the machine coming back), qmp_events.py's bound.
QUIET_S = 180
DONE = re.compile(r'block shutdown\.done why="?mcp-reboot"? .*?quiet=(true|false) ms=(\d+) budget_ms=(\d+)')


def mirror_port(cfg):
    """The port of CONFIG.TXT's last `mirror=<host>:<port>` line, or None."""
    port = None
    for line in cfg.splitlines():
        m = re.fullmatch(r"mirror=[^:\s]+:(\d+)\s*", line)
        if m:
            port = int(m.group(1))
    return port


def judge(text):
    """(green, what) of the listener's lines of one MCP restart."""
    m = DONE.search(text)
    if not m:
        return False, "no `block shutdown.done why=mcp-reboot` line reached the listener"
    quiet, ms, budget = m.group(1) == "true", int(m.group(2)), int(m.group(3))
    what = f"the storage stopped {'quiet' if quiet else 'NOT quiet'} in {ms} ms (budget {budget} ms)"
    return quiet and ms <= budget, what


def grows(path, until):
    """Waits while `path` grows until `until(text)` holds; red after QUIET_S without growth."""
    size, grew = -1, time.time()
    while True:
        text = open(path, errors="replace").read() if os.path.exists(path) else ""
        if until(text):
            return text
        if len(text) != size:
            size, grew = len(text), time.time()
        elif time.time() - grew >= QUIET_S:
            return text
        time.sleep(0.5)


def back(o):
    """The machine answers MCP again after its restart (red after QUIET_S of no answer)."""
    end = time.time() + QUIET_S
    while time.time() < end:
        try:
            err, t, _ = mp.call(o, "version", {}, timeout=10)
            if not err:
                return t
        except SystemExit:
            pass
        time.sleep(2)
    return None


def main(argv=None):
    o = mp.options(sys.argv[1:] if argv is None else argv, positional=1, flags=("--restart-now",), values=("--out",))
    if not o.flags["--restart-now"]:
        raise SystemExit("RED: not run: this script restarts the Mini-PC, which runs only with Georg's OK while he sits at it; "
                         "the desk says so with --restart-now")
    out = o.values["--out"] or "target/minipc/reboot-quiet"
    os.makedirs(out, exist_ok=True)
    cfg = ktests.config_text(o)
    port = mirror_port(cfg)
    need(port is not None, "CONFIG.TXT sends the console to a listener (mirror=<host>:<port>)",
         "no mirror= line: the storage stop's lines would reach nobody (CONFIG is Georg's)")
    need(os.path.exists(LISTENER), f"V1's listener {LISTENER}")
    path = os.path.join(out, "listener.txt")
    if os.path.exists(path):
        os.remove(path)
    lp = subprocess.Popen(["node", LISTENER, str(port), path], stdout=subprocess.DEVNULL, stderr=subprocess.STDOUT)
    try:
        grows(path, lambda t: f"listening on UDP port {port}" in t)
        need(lp.poll() is None, f"the listener runs on UDP port {port}")
        level = ktests.level_to_restore(o, cfg)
        ktests.set_level(o, LEVEL)
        try:
            print("restarting the Mini-PC now (MCP reboot)", flush=True)
            err, t, _ = mp.call(o, "reboot", {})
            need(not err, "MCP reboot answered", t)
            text = grows(path, lambda t: "mirror ended" in t)
            ok, what = judge(text)
            for line in text.splitlines():
                if re.search(r"block shutdown\.(disk|layer|done)|mcp reboot\.(synced|sync_timeout|sync_skipped)", line):
                    print(f"  {line.strip()}", flush=True)
            v = back(o)
            need(v is not None, "the Mini-PC answers MCP again after the restart")
        finally:
            ktests.restore_level(o, level)
    finally:
        lp.terminate()
        lp.wait()
    need(ok, what, f"listener lines: {path}")
    print(f"GREEN: {what}", flush=True)


if __name__ == "__main__":
    main()

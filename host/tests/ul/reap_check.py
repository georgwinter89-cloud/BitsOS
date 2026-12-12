#!/usr/bin/env python3
"""W67-4: init collects an orphan on BitsOS, driven over MCP (our own QEMU only).

Usage: reap_check.py <mcp port> <token> <serial log>
MCP's run starts `sh -c 'sleep 3 & echo $!'` as user 1000: the shell ends at once, its sleep is handed to init.
Green when the sleep's parent is PID 1 while it runs, it then leaves the process table (no zombie under init)
and the serial log has init's line `init: reaped pid <pid> (exit 0)` but none of init's lines for the round's own
collecting (a harvest thread that did not start or whose wait failed)."""
import os
import re
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from mcp_scenario import Session, need  # noqa: E402

PORT, TOKEN, LOG = int(sys.argv[1]), sys.argv[2], sys.argv[3]
S = None


def sh(cmd):
    """stdout of `sh -c cmd` run as uid 1000; a non-zero exit is red."""
    code, out, err = S.run("/bin/sh", ["-c", cmd], 10000)
    need(code == 0, f"sh -c {cmd!r} ended with exit 0", err)
    return out


def stat(pid):
    """(state, ppid) of pid, or None once /proc has no such process."""
    text = sh(f"cat /proc/{pid}/stat 2>/dev/null || echo GONE")
    if "GONE" in text:
        return None
    m = re.search(r"\) (\S) (\d+) ", text)
    need(m is not None, f"/proc/{pid}/stat is readable", text)
    return m.group(1), int(m.group(2))


def logged(pid):
    with open(LOG, "rb") as f:
        return f"init: reaped pid {pid} (exit 0)".encode() in f.read()


def main():
    global S
    S = Session(PORT, TOKEN, "ul-reap", 240, 60)
    text = sh("sleep 3 >/dev/null 2>&1 </dev/null & echo ORPHAN=$!")
    m = re.search(r"ORPHAN=(\d+)", text)
    need(m is not None, "the shell left a sleep behind and ended", text)
    pid = int(m.group(1))
    first = stat(pid)
    need(first is not None and first[1] == 1, f"the orphan {pid} is init's child while it runs", f"{first}")
    end = time.time() + 60
    seen = first
    while seen is not None and time.time() < end:
        time.sleep(1)
        seen = stat(pid)
    need(seen is None, f"the orphan {pid} left the process table after its end (no zombie under init)", f"last state {seen}")
    end = time.time() + 30
    while not logged(pid) and time.time() < end:
        time.sleep(1)
    need(logged(pid), f"init's log names it: reaped pid {pid} (exit 0)")
    with open(LOG, "rb") as f:
        log = f.read()
    # The round's own collecting reaps the orphan with the same line, so only init's fallback lines tell it apart.
    fell_back = [m for m in (b"no thread to collect ended children", b"the collecting thread's ") if m in log]
    need(not fell_back, "init's harvest thread collected it: no round fallback", f"{fell_back}")
    print("ul reap: the check is green")


main()

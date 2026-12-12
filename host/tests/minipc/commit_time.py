#!/usr/bin/env python3
"""vs/80's commit budget on the real Mini-PC (Georg 28.11.2026: QEMU checks only that the commits are right, the
budget is judged on the machine, in a run without a screen: this script, which the desk runs over MCP).

Usage: commit_time.py <host[:port]> [--tls DIR|auto] [--token-file F]
  1. 4 MiB written into /data with fsync (MCP's run, uid 1000, in its home folder), nothing else asked of the machine.
  2. The same while a reader streams the biggest file of the stick in the Background class (ionice -c3, as the
     FS-13 preload).
Green: the commits ran (`bitsvol.commit.count` grew) and none was over its budget (`bitsvol.commit.slow` did not
grow; crates/bitsvol/src/timing.rs: 1 s plus the carried bytes at 1 MiB/s). The counters count at any log level, so
the machine's level stays as it is; the desktop stays too (nothing here needs the screen or stops a program).
Exit 0 = green."""
import json
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ktests  # noqa: E402
import mp  # noqa: E402
from mp import need  # noqa: E402

DIR = "/data/home/1000/kr-commit-time"
MIB = 4
# The journal's next commit (5 s) and the write-back of what dd left, as vs/80's QEMU half waits.
SETTLE_S = 8
# How long a run over MCP may take (4 MiB on the stick at its slowest is about 4 s; dd, find, rm).
WAIT_MS = 180000


def counters(o):
    err, t, _ = mp.call(o, "metrics", {"name": "bitsvol.commit", "last": 4, "max": 1, "agg": "last"})
    need(not err and "bitsvol.commit.count" in t, "the commit counters are in MCP metrics", t)
    return mp.metrics(t)[0]


def judged(tag, a, b):
    """(commits, slow, line) between two counter readings."""
    d = {k: b.get(k, 0) - a.get(k, 0) for k in b}
    n, slow = int(d.get("bitsvol.commit.count", 0)), int(d.get("bitsvol.commit.slow", 0))
    held = d.get("bitsvol.commit.ns", 0) / 1e6
    line = (f"{tag}: {n} commits, {slow} over budget, held {held:.1f} ms in all, before the lock "
            f"{d.get('bitsvol.commit.preflush_ns', 0) / 1e6:.1f} ms, flushes {int(d.get('bitsvol.commit.flushes', 0))}, "
            f"bytes {int(d.get('bitsvol.commit.bytes', 0))}, covered {int(d.get('bitsvol.commit.covered_bytes', 0))}")
    return n, slow, line


def phase(o, tag, name):
    a = counters(o)
    t0 = time.time()
    err, t, _ = ktests.sh(o, f"dd if=/dev/urandom of={DIR}/{name} bs=64k count={MIB * 16} conv=fsync 2>&1", WAIT_MS)
    need(not err and "ended: exit 0" in t, f"{tag}: {MIB} MiB written into /data with fsync ({time.time() - t0:.1f} s)", t)
    time.sleep(SETTLE_S)
    n, slow, line = judged(tag, a, counters(o))
    print(line, flush=True)
    need(n > 0, f"{tag}: the write was committed", line)
    lines = mp.call(o, "log", {"subsystem": "bitsvol", "name": "commit.slow", "max": 20})[1] if slow else ""
    need(not slow, f"{tag}: no commit over its budget", f"{line}\n{lines}")


def biggest_stick_file(o):
    err, t, _ = ktests.sh(o, "find /boot/BITSOS2 -type f -size +32768k 2>/dev/null | head -n 1", WAIT_MS)
    m = re.search(r"^(/boot/BITSOS2/\S+)$", t, re.M)
    need(not err and m, "a file of 32 MiB or more on the stick for the reader", t)
    return m.group(1)


def main(argv=None):
    o = mp.options(sys.argv[1:] if argv is None else argv, positional=1)
    err, t, _ = mp.call(o, "read_file", {"path": "/run/bitsos/data-state", "encoding": "text"})
    state = "" if err else json.loads(t).get("text", "")
    need(state.startswith("mounted pool rw"), "/data is mounted read-write", t)
    print(f"/data: {state.strip()}", flush=True)
    err, t, _ = ktests.sh(o, f"mkdir -p {DIR}", WAIT_MS)
    need(not err and "ended: exit 0" in t, f"{DIR} made", t)
    try:
        phase(o, "alone", "a")
        big = biggest_stick_file(o)
        err, t, _ = ktests.sh(o, f"ionice -c3 cat {big} > /dev/null", 1000)
        need("Still running" in t or "ended: exit 0" in t, f"the Background reader streams {big}", t)
        time.sleep(1)
        phase(o, "with the reader", "b")
    finally:
        ktests.sh(o, f"rm -rf {DIR}", WAIT_MS)
    print("GREEN: no /data commit over its budget on the machine, alone and beside the Background reader", flush=True)


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""W67 (JM): the Steam jam over MCP (host/tests/fs/55-jam.sh). Runs /bin/fs-jam as uid 1000 in /data, then reads
the kernel's trace (trace.lock_wait: waits over 5 ms; trace.lock_hold: a waiter that slept a slice names the holder,
its state and where it took the lock) and its counters, writes them out, and judges:
- fs-jam ended with exit 0 and every call succeeded (no swallowed error);
- the cache was full: the page cache's reclaim ran during the jam (else the jam was not reproduced);
- by progress: the traced waits on vfs.sb.ns summed over the run stay under NS_MS_PER_STEP per writer step (the
  jam's mark: every name change of the volume queued behind one that waited for the device);
- no wait on vfs.sb.ns, ext4.vol, mm.as or bitsvol.pool longer than its guard in BOUNDS_MS, no hold report beyond
  it, and no desktop call longer than DESK_BOUND_MS (seconds-long freezes, QEMU-generous);
- by progress: the desktop process finished at least DESK_PER_KSTEP calls per 1000 writer steps (the jam's mark
  for the desktop: its calls queued behind the writers' name changes);
- no program was ended for memory (the OOM killer) and no never-failing allocation failed during the run: the
  desktop's services must survive a full page cache;
- the trace lost nothing in the jam's window (an overwritten ring could hide the longest wait).
The bounds are QEMU-generous (CONTRACTS section 4): below bitsvol lies a FAT image on an emulated USB stick, whose
commits take seconds, and the longest single wait varies a lot from run to run (the host's load, when a commit meets
the stick). Wave 67's runs without the fixes: vfs.sb.ns summed 638 s over 40115 writer steps (16 ms a step; the first
program version 1551 s over 12049, 129 ms), the longest wait 5.2 s (30 s), a desktop call 5.2 s (31 s), 48 and 44
desktop calls per 1000 writer steps; with them: 53 s over 60163 steps (0.9 ms a step), 3.1 s, 3.2 s, 68 calls; a
later run 12.5 s over 69380 steps (0.2 ms), 0.56 s, 0.57 s, 62 calls; the last 1.6 ms a step, 2.7 s, 2.7 s, 74
calls. mm.as stayed under 0.1 s in every run. The single-wait bounds (BOUNDS_MS, DESK_BOUND_MS) were 1 s and 2 s at
first; the runs with the fixes broke them (3.2 s for a desktop call), so they stand at QEMU-generous values that the
runs without the fixes do not break either: those runs fail by progress (NS_MS_PER_STEP, DESK_PER_KSTEP).

Usage: jam_check.py <mcp host port> <token> <run dir> <fill MiB>"""
import collections
import os
import re
import sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from mcp_scenario import Session, need  # noqa: E402

PORT, TOKEN, RUN_DIR, FILL_MIB = int(sys.argv[1]), sys.argv[2], sys.argv[3], int(sys.argv[4])
DIR = "/data/home/1000/jam"
JAM_S, THREADS, MBPS = 90, 16, 28
# QEMU-generous bounds per lock (the Mini-PC saw 2.7 to 14 s on these locks on 03.12.; the module text has the
# numbers before and after the fixes).
BOUNDS_MS = {"vfs.sb.ns": 15000, "ext4.vol": 10000, "mm.as": 1000, "bitsvol.pool": 20000}
DESK_BOUND_MS = 15000
NS_MS_PER_STEP = 5.0
DESK_PER_KSTEP = 55


def uptime(c):
    _, out, _ = c.run("/bin/cat", ["/proc/uptime"], 10000)
    return float(out.split()[0])


def counters(c, prefixes):
    """The last value of each kernel counter whose name starts with one of `prefixes`."""
    text = c.tool("metrics", {"name": ",".join(prefixes), "last": 10, "max": 1, "agg": "last"})
    vals = {}
    for line in text.splitlines()[1:]:
        p = line.split()
        if len(p) >= 3 and p[-1] != "-":
            vals[p[0]] = int(float(p[-1]))
    return vals


def trace(c, t0, t1):
    """Every trace entry of subsystem lock from t0 to t1 (paged forward), and the entries the rings overwrote."""
    lines, frm, lost = [], t0, 0
    while True:
        text = c.tool("events", {"from": frm, "to": t1, "source": "trace", "subsystem": "lock", "max": 2000})
        head, *rest = text.splitlines()
        m = re.search(r"trace_overwritten=(\d+)", head)
        lost = max(lost, int(m.group(1)) if m else 0)
        lines += rest
        if " more=1" not in head or not rest:
            return lines, lost
        last = re.match(r"~\d+\.\d+ \[\s*([\d.]+)\]", rest[-1])
        need(last is not None, "trace lines carry their time", rest[-1])
        frm = float(last.group(1)) + 1e-9


def thread_names(c):
    """Thread id -> name (MCP `sched` with its thread list; the trace names threads by id)."""
    names = {}
    for line in c.tool("sched", {"threads": True, "max": 10000}).splitlines():
        p = line.split()
        if len(p) >= 4 and p[0].isdigit() and p[3] in ("running", "runnable", "sleeping", "dead"):
            names[p[0]] = p[1]
    return names


def oom_lines():
    """The OOM killer's lines in the guest's serial log (what it ended, and how big it was)."""
    try:
        with open(os.path.join(RUN_DIR, "serial.log"), "rb") as f:
            return "\n".join(l for l in f.read().decode("utf-8", "replace").splitlines() if " oom." in l)
    except OSError as e:
        return f"(no serial log: {e})"


def field(line, key):
    m = re.search(rf"\b{key}=(\S+)", line)
    return m.group(1) if m else None


def main():
    c = Session(PORT, TOKEN, "w67-jam", 600, 1200)
    _, out, _ = c.run("/bin/sh", ["-c", "grep ' /data ' /proc/mounts; cat /proc/meminfo | head -3"], 20000)
    need(" ext4 " in out, "/data is ext4", out)
    t0 = uptime(c)
    counter_names = ["vfs.reclaim", "mm.reclaim", "mm.alloc.nofail", "mm.oom", "vfs.dirty_balance", "bitsvol.commit", "trace.hold"]
    before = counters(c, counter_names)
    code, out, err = c.run("/bin/fs-jam", [DIR, str(FILL_MIB), str(JAM_S), str(THREADS), str(MBPS)], 1000 * (JAM_S + 600))
    t1 = uptime(c)
    after = counters(c, counter_names)
    print(out, end="")
    print(err, end="")
    open(os.path.join(RUN_DIR, "fs-jam.out"), "w").write(out + err)
    lines, lost = trace(c, t0, t1)
    thread_of = thread_names(c)
    open(os.path.join(RUN_DIR, "trace.txt"), "w").write("\n".join(lines) + "\n")
    delta = {k: after.get(k, 0) - before.get(k, 0) for k in sorted(set(after) | set(before))}
    for k, v in delta.items():
        print(f"counter {k} +{v} (now {after.get(k, 0)})")

    waits = collections.defaultdict(list)
    holds = collections.defaultdict(list)
    for l in lines:
        lock = field(l, "lock")
        if " trace.lock_wait " in l:
            waits[lock].append(int(field(l, "us")) // 1000)
        elif " trace.lock_hold " in l:
            holds[lock].append(l)
    print("lock waits over 5 ms (count, longest ms, summed ms):")
    for lock, v in sorted(waits.items(), key=lambda kv: -max(kv[1])):
        print(f"  {lock}: {len(v)} {max(v)} {sum(v)}")
    print("hold reports (lock: count, longest held_ms; by holder state and site):")
    for lock, ls in sorted(holds.items()):
        by = collections.Counter((field(l, "state"), field(l, "site"), thread_of.get(field(l, "holder"), "?")) for l in ls)
        print(f"  {lock}: {len(ls)} {max(int(field(l, 'held_ms')) for l in ls)}")
        for (state, site, who), n in by.most_common(8):
            print(f"    {n:5} {state:9} {who:16} {site}")

    need(code == 0 and "jam: error" not in out, "fs-jam ended with exit 0, every call succeeded", out + err)
    w = re.search(r"jam: writers threads=(\d+) ms=(\d+) ops=(\d+) bytes=(\d+) renames=(\d+) replaced=(\d+) unlinks=(\d+)", out)
    d = re.search(r"jam: desk calls=(\d+) max_us=(\d+) gap_ops=(\d+)", out)
    need(w is not None and d is not None, "fs-jam wrote its summary", out)
    need(int(w.group(1)) == THREADS and int(w.group(6)) > 0 and int(w.group(7)) > 0,
         "all writers ran, renames replaced files and files were removed", w.group(0))
    need(delta.get("vfs.reclaim.pages", 0) > 0, "the page cache was full: reclaim took pages during the run", delta)
    need(lost == 0, "the trace rings overwrote nothing in the run's window", f"{lost} entries lost")
    need(delta.get("mm.oom.kills", 0) == 0, "no program was ended for memory during the run", oom_lines())
    need(delta.get("mm.alloc.nofail_failed", 0) == 0, "no never-failing allocation failed during the run", oom_lines())
    steps = max(int(w.group(3)), 1)
    per_step = sum(waits.get("vfs.sb.ns", [])) / steps
    need(per_step <= NS_MS_PER_STEP, f"vfs.sb.ns waits summed {per_step:.1f} ms per writer step (bound {NS_MS_PER_STEP})")
    desk = int(d.group(1)) * 1000 / steps
    need(desk >= DESK_PER_KSTEP, f"the desktop finished {desk:.0f} calls per 1000 writer steps (at least {DESK_PER_KSTEP})", d.group(0))
    for lock, bound in BOUNDS_MS.items():
        longest = max(waits.get(lock, [0]))
        need(longest <= bound, f"no wait on {lock} beyond {bound} ms (longest {longest} ms)")
        held = max((int(field(l, "held_ms")) for l in holds.get(lock, [])), default=0)
        need(held <= bound, f"no holder of {lock} named beyond {bound} ms (longest {held} ms)",
             "\n".join(l for l in holds.get(lock, []) if int(field(l, "held_ms")) > bound)[:3000])
    need(int(d.group(2)) <= DESK_BOUND_MS * 1000, f"no desktop call took longer than {DESK_BOUND_MS} ms", d.group(0))


main()

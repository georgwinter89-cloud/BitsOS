#!/usr/bin/env python3
"""WT (step 57a): winetest's reports as one row per test unit. Reads a plain winetest report (`winetest -o FILE`,
the format WineHQ publishes on test.winehq.org) or a work folder of wt-loop.sh (items/<item>/report.txt, rc,
quiet or big, out.txt and the snapshots of /proc/bitsos/syscalls before and after the item).

Usage: wt_rows.py REPORT|WORKDIR...   (rows as TSV on stdout, header first)

A unit's verdict comes from winetest's own lines: `<module>:<unit> start <source>`, the unit's summary lines
`<pid>:<unit>: N tests executed (T marked as todo, F as flaky, X failures), S skipped.` (children print their own,
they are summed) and `<module>:<unit>:<pid> done (<code>) in <s>s <bytes>B`. winetest ends a unit after its own limit
with code 258 (WAIT_TIMEOUT); a code outside 0..255 is the NTSTATUS of a crash (0xc0000005 is -1073741819)."""
import os
import re
import sys

COLS = ["unit", "result", "passed", "failed", "skipped", "todo", "crashed", "timed_out", "exit", "secs", "item", "gaps", "first"]
NAME = r"[A-Za-z0-9_.+-]+"
START = re.compile(rf"^({NAME}):({NAME}) start(?: (\S+))?\s*$")
DONE = re.compile(rf"^({NAME}):({NAME}):([0-9a-fA-F]+) done \((-?\d+)\)(?: in (\d+)s)?")
SUMMARY = re.compile(rf"^([0-9a-fA-F]+):{NAME}: (\d+) tests executed \((\d+) marked as todo, (?:\d+ as flaky, )?(\d+) failures?\), (\d+) skipped\.")
# A failure line of any process of the unit; a process that crashed printed them but no summary.
FAILED = re.compile(r"^\S+:\d+: (?:Test failed|Test succeeded inside todo block)")
TODO = re.compile(r"^\S+:\d+: Test marked todo")
TELLING = re.compile(r"Test failed|Test succeeded inside todo|Unhandled exception")
TIMEOUT = 258
FIRST = 4
ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../.."))
# The one list of V2's answers that are Linux's own or a fall-back (the ktest ul.wine.console holds it).
WINE_KTEST = os.path.join(ROOT, "crates/userland/src/ktests/wine.rs")


def accepted():
    """The keys of ACCEPTED in the Wine ktest, read from its source (one list, one place)."""
    text = open(WINE_KTEST, encoding="utf-8").read()
    block = text.split("const ACCEPTED", 1)[1].split("];", 1)[0]
    keys = re.findall(r'\(\s*"([^"]+)"\s*,', block)
    if not keys:
        raise SystemExit(f"RED: no ACCEPTED list in {WINE_KTEST}")
    return set(keys)


def unanswered(text):
    """{key: count} of /proc/bitsos/syscalls: ENOSYS calls, ioctl and socket option gaps (as the ktest reads them)."""
    out = {}
    for l in text.splitlines():
        w = l.split()
        if len(w) == 5 and w[4] == "ENOSYS" and w[2].startswith("calls="):
            out[f"enosys {w[1]}"] = int(w[2][6:])
        elif len(w) == 5 and w[:2] == ["gap", "ioctl"] and w[3] == "ENOTTY":
            out[f"ioctl {w[2].removeprefix('cmd=')}"] = int(w[4].removeprefix("count="))
        elif len(w) == 6 and w[:2] == ["gap", "sockopt"] and w[4] == "ENOPROTOOPT":
            out[f"sockopt {w[2]} {w[3]}"] = int(w[5].removeprefix("count="))
    return out


def new_gaps(before, after, ok):
    """'key (+n)' for every count that rose and is not accepted, most first."""
    b, a = unanswered(before), unanswered(after)
    rose = [(k, n - b.get(k, 0)) for k, n in a.items() if n > b.get(k, 0) and k not in ok]
    return [f"{k} (+{d})" for k, d in sorted(rose, key=lambda x: (-x[1], x[0]))]


def clean(s):
    return " ".join(s.replace("\t", " ").split())[:240]


def ended_note(ended):
    """What the loop's end of an item says: None, "quiet" (silent for its QUIET seconds) or "big N" (N bytes)."""
    if ended == "quiet":
        return ", silent too long"
    return f", the loop ended it at {ended.split()[1]} bytes of output" if ended else ""


def verdict(u, ended):
    """Fills result, passed, failed, crashed, timed_out of a parsed unit."""
    # Summaries count what their process saw; the lines also count a process that died before its summary.
    code, ran = u["exit"], u["executed"]
    fails = u["failures"] = max(u["failures"], u["lines_failed"])
    u["todo"] = max(u["todo"], u["lines_todo"])
    u["crashed"] = u["timed_out"] = 0
    if code is None:
        u["result"], u["timed_out"] = ("timeout", 1) if ended == "quiet" else ("cut", 0)
        u["notes"].append(f"(no done line: the run ended inside this unit{ended_note(ended)})")
    elif code == TIMEOUT:
        u["result"], u["timed_out"] = "timeout", 1
        u["notes"].append("(winetest ended it at its own limit)")
    elif code < 0 or code > 255:
        u["result"], u["crashed"] = "crashed", 1
        u["notes"].append(f"(ended with 0x{code & 0xffffffff:08x})")
    elif u["pid"] not in u["summaries"]:
        u["result"] = "failed"
        u["notes"].append(f"(no summary line of the unit's own process, exit {code})")
    elif fails or code:
        u["result"] = "failed"
    elif ran == 0 and u["skipped"]:
        u["result"] = "skipped"
    else:
        u["result"] = "passed"
    u["passed"], u["failed"] = max(ran - fails, 0), fails


def first_lines(notes, log):
    """The verdict's own notes, then the unit's failure lines (or its last lines when it has none)."""
    telling = [l for l in log if TELLING.search(l)]
    return " | ".join(clean(l) for l in (notes + (telling or log[-FIRST:]))[:FIRST])


def parse(text, item="-", ended=None, gaps="n/a"):
    """The rows of one report's units, in report order."""
    rows, u = [], None

    def close(unit, e):
        verdict(unit, e)
        unit.update(first=first_lines(unit["notes"], unit["log"]), item=item, gaps=gaps)
        rows.append(unit)

    lines = text.splitlines()
    if "Test output:" in lines:
        lines = lines[lines.index("Test output:") + 1:]
    for l in lines:
        m = START.match(l)
        if m:
            if u:
                close(u, None)
            u = {"unit": f"{m[1]}:{m[2]}", "exit": None, "pid": None, "secs": "-", "executed": 0, "failures": 0, "todo": 0,
                 "skipped": 0, "summaries": set(), "lines_failed": 0, "lines_todo": 0, "log": [], "notes": []}
            continue
        if not u:
            continue
        m = DONE.match(l)
        if m and f"{m[1]}:{m[2]}" == u["unit"]:
            u["exit"], u["pid"], u["secs"] = int(m[4]), m[3].lower(), m[5] or "-"
            close(u, None)
            u = None
            continue
        m = SUMMARY.match(l)
        if m:
            u["summaries"].add(m[1].lower())
            for k, g in (("executed", 2), ("todo", 3), ("failures", 4), ("skipped", 5)):
                u[k] += int(m[g])
            continue
        u["lines_failed"] += bool(FAILED.match(l))
        u["lines_todo"] += bool(TODO.match(l))
        u["log"].append(l)
    if u:
        close(u, ended)
    return rows


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read()


def from_work(work, ok):
    """Rows of every item of a wt-loop.sh work folder; an item without a report is one row of its own."""
    rows = []
    items = os.path.join(work, "items")
    if not os.path.isdir(items):
        raise SystemExit(f"RED: {work} has no items/ (wt-loop.sh ran no item there)")
    for name in sorted(os.listdir(items)):
        d = os.path.join(items, name)
        has = lambda f: os.path.exists(os.path.join(d, f))
        if not has("rc"):
            continue
        item = name.replace("@", ":")
        gaps = "n/a"
        if has("sys-before.txt") and has("sys-after.txt"):
            gaps = ", ".join(new_gaps(read(os.path.join(d, "sys-before.txt")), read(os.path.join(d, "sys-after.txt")), ok)) or "-"
        ended = "quiet" if has("quiet") else (f"big {read(os.path.join(d, 'big')).strip()}" if has("big") else None)
        got = parse(read(os.path.join(d, "report.txt")), item, ended, gaps) if has("report.txt") else []
        if not got:
            out = read(os.path.join(d, "out.txt")).splitlines() if has("out.txt") else []
            rc = read(os.path.join(d, "rc")).strip()
            note = [f"(no report{ended_note(ended)})"] if ended else []
            rows.append({"unit": item, "result": "noreport", "passed": 0, "failed": 0, "skipped": 0, "todo": 0, "crashed": 0,
                         "timed_out": int(ended == "quiet"), "exit": f"wine:{rc}", "secs": "-", "item": item, "gaps": gaps,
                         "first": " | ".join(clean(l) for l in note + out[-FIRST:][:FIRST - len(note)]) or "(no output)"})
        rows += got
    return rows


def rows_of(paths):
    ok = accepted()
    rows = []
    for p in paths:
        rows += from_work(p, ok) if os.path.isdir(p) else parse(read(p))
    return rows


def write(rows, f=sys.stdout):
    f.write("\t".join(COLS) + "\n")
    for r in rows:
        f.write("\t".join(str(r["exit"] if c == "exit" and r["exit"] is not None else ("-" if c == "exit" else r[c])) for c in COLS) + "\n")


def load(path):
    """Rows written by write(), as dicts of strings."""
    lines = read(path).splitlines()
    if not lines or lines[0].split("\t") != COLS:
        raise SystemExit(f"RED: {path} is no rows file of wt_rows.py")
    return [dict(zip(COLS, l.split("\t"))) for l in lines[1:] if l]


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    write(rows_of(sys.argv[1:]))

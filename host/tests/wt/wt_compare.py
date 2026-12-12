#!/usr/bin/env python3
"""WT (step 57a): the gaps between two sides of winetest. A gap is a unit that passed in every CachyOS run and failed,
crashed, timed out or left no report on V2 (and failed again when V2 ran it alone, if it did). Its likely cause is the
unanswered calls V2 counted while the unit ran alone (wt-loop.sh's snapshots of /proc/bitsos/syscalls), else while its
module ran; the causes most units share come first.

Usage: wt_compare.py --cachyos ROWS [--cachyos ROWS] --v2 ROWS [--alone ROWS] --out DIR
ROWS are files of wt_rows.py. Writes DIR/units.tsv (every unit's class), DIR/gaps.tsv and DIR/gaps.md; prints the
counts. A unit whose CachyOS runs disagree is flaky, never a gap; one that passes when V2 runs it alone is flaky on V2."""
import argparse
import os
import sys
from collections import Counter

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from wt_rows import load  # noqa: E402

BAD = {"failed", "crashed", "timeout", "cut", "noreport"}
CLASSES = ["gap", "skipped-v2", "flaky-v2", "flaky-cachyos", "both-pass", "cachyos-not-pass", "v2-missing"]


def row(rows, unit):
    """A unit's row, or its module's when the module's item left no report (one row for all its units)."""
    return rows.get(unit) or rows.get(unit.split(":", 1)[0])


def classify(cachy, v2, alone):
    """{unit: class} over every unit CachyOS ran."""
    out = {}
    for unit in cachy[0]:
        seen = [run.get(unit, {}).get("result", "missing") for run in cachy]
        v = (row(v2, unit) or {}).get("result")
        a = alone.get(unit, {}).get("result")
        if len(set(seen)) > 1:
            out[unit] = "flaky-cachyos"
        elif seen[0] != "passed":
            out[unit] = "cachyos-not-pass"
        elif v is None:
            out[unit] = "v2-missing"
        elif v in BAD:
            out[unit] = "flaky-v2" if a == "passed" else "gap"
        elif v == "skipped":
            out[unit] = "skipped-v2"
        else:
            out[unit] = "both-pass"
    return out


def causes(unit, v2, alone):
    """(keys, where): the unit's new unanswered calls, from its run alone if there was one."""
    for rows, where in ((alone, "alone"), (v2, "module")):
        r = row(rows, unit)
        if r and r["gaps"] not in ("-", "n/a", ""):
            return [g.rsplit(" (+", 1)[0] for g in r["gaps"].split(", ")], where
    r = alone.get(unit) or row(v2, unit)
    return [f"no unanswered call counted ({r['result']})"], "-"


def table(head, rows):
    esc = lambda s: str(s).replace("|", "\\|")
    return "\n".join(["| " + " | ".join(head) + " |", "|" + "---|" * len(head)] + ["| " + " | ".join(esc(c) for c in r) + " |" for r in rows])


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--cachyos", action="append", required=True)
    p.add_argument("--v2", required=True)
    p.add_argument("--alone")
    p.add_argument("--out", required=True)
    a = p.parse_args()
    by_unit = lambda path: {r["unit"]: r for r in load(path)}
    cachy = [by_unit(f) for f in a.cachyos]
    v2 = by_unit(a.v2)
    alone = by_unit(a.alone) if a.alone else {}
    cls = classify(cachy, v2, alone)
    gaps = sorted(u for u, c in cls.items() if c == "gap")
    keyed = {u: causes(u, v2, alone) for u in gaps}
    freq = Counter(k for u in gaps for k in keyed[u][0])
    # Each gap under its most common cause; the groups by size.
    primary = {u: max(keyed[u][0], key=lambda k: (freq[k], k)) for u in gaps}
    groups = Counter(primary.values())
    order = sorted(gaps, key=lambda u: (-groups[primary[u]], primary[u], u))

    os.makedirs(a.out, exist_ok=True)
    with open(os.path.join(a.out, "units.tsv"), "w") as f:
        f.write("unit\tclass\n" + "".join(f"{u}\t{cls[u]}\n" for u in sorted(cls)))
    gap_rows = []
    for u in order:
        r = alone.get(u) or row(v2, u)
        keys, where = keyed[u]
        gap_rows.append([u, primary[u], r["result"], f"{r['failed']} of {int(r['passed']) + int(r['failed'])}", r["exit"],
                         ", ".join(keys), where, r["first"]])
    head = ["unit", "cause", "V2", "failed", "exit", "unanswered calls", "counted", "first lines"]
    with open(os.path.join(a.out, "gaps.tsv"), "w") as f:
        f.write("\t".join(head) + "\n" + "".join("\t".join(map(str, r)) + "\n" for r in gap_rows))
    n = Counter(cls.values())
    counts = ", ".join(f"{c} {n[c]}" for c in CLASSES)
    runs = len(cachy)
    md = [f"Units CachyOS ran: {len(cls)} ({runs} CachyOS run{'s' if runs > 1 else ''}"
          f"{'' if runs > 1 else ': flaky units cannot be told apart'}); V2 rows: {len(v2)}; run alone on V2: {len(alone)}.",
          "", counts, "", "Causes, most units first:", "",
          table(["cause", "units", "for example"], [[k, c, ", ".join(u for u in order if primary[u] == k)[:160]] for k, c in sorted(groups.items(), key=lambda x: (-x[1], x[0]))]),
          "", "Gaps (passed on CachyOS, not on V2):", "", table(head, gap_rows)]
    skipped = sorted(u for u, c in cls.items() if c == "skipped-v2")
    if skipped:
        md += ["", "Skipped on V2 only (passed on CachyOS):", "", table(["unit", "first lines"], [[u, v2[u]["first"]] for u in skipped])]
    with open(os.path.join(a.out, "gaps.md"), "w") as f:
        f.write("\n".join(md) + "\n")
    print(counts)


if __name__ == "__main__":
    main()

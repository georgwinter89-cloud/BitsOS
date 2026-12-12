#!/usr/bin/env python3
"""Reads the round file of the RX 9070 XT's first desktop round (plan/guides/gaming-pc-runde3.md: the desk's MCP
answers of gpu_round, gpu_picture and gpu_copycheck, each under `=== <tool> <json arguments> ===`, the journal of
the `log` tool under `=== log {...} ===`, Georg's words under `=== georg {} ===`) and lists every row of
plan/spec/gpu-rdna4.md section 7 by its key: confirmed, confirmed in part, refuted, or not reached (and what would
reach it).

  python3 host/gaming-pc/gx-runde-eval.py <round file> [--fake <protocol of the fake card>] [--root <repo>]

The start at boot's chain is judged by the measurement's evaluator itself: the view `gpu_round view=protocol` is
the start in the measurement protocol's form, its stages are compared with Linux's trace as gx-messung-eval.py
compares them (gx_messung_stages), and every row this script has no round check for is the measurement's check on
that protocol (gx_messung_rows), its "not measurable" read as "not reached". The protocol's line numbers count from
the view's first line.

Exit 0: every stage that ran agrees and no row is refuted; 1: a difference, a refuted row or an error of this
script (a row without a check, a check that is no row); 2: the file is no round file of this format.
"""

import argparse
import os
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from gx_messung_proto import Proto  # noqa: E402
from gx_messung_rows import CHECKS as MESSUNG, spec_keys  # noqa: E402
from gx_messung_stages import evaluate_stages  # noqa: E402
from gx_runde_file import FORMAT, Round  # noqa: E402
from gx_runde_rows import CHECKS as RUNDE  # noqa: E402
from gx_runde_w47 import CHECKS as W47  # noqa: E402
from gx_runde_pm import CHECKS as PM  # noqa: E402
from gx_runde_idle import CHECKS as IDLE  # noqa: E402

# RD's checks and wave 47's joined ones (BW's and MS's rows); a key in both would be one row judged twice.
assert not set(RUNDE) & set(W47), sorted(set(RUNDE) & set(W47))
assert not set(PM) & set(IDLE), sorted(set(PM) & set(IDLE))
CHECKS = {**RUNDE, **W47, **PM, **IDLE}

WORDS = {"confirmed": "confirmed", "in part": "confirmed in part", "refuted": "refuted", "not reached": "not reached", "not measurable": "not reached"}


def verdict(key, rd, p):
    f = CHECKS.get(key)
    if f is not None:
        return f(rd)
    g = MESSUNG.get(key)
    if g is None:
        return None
    if p is None:
        return "not reached", "the round file has no answer of gpu_round view=protocol"
    v, why = g(p)
    return ("not reached" if v == "not measurable" else v), why


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("round")
    ap.add_argument("--fake")
    ap.add_argument("--root")
    a = ap.parse_args()
    root = a.root or os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
    rd = Round(a.round)
    if rd.format != FORMAT:
        print(f"{a.round}: no round file of format {FORMAT} (its first line must be RUNDE format={FORMAT})")
        return 2
    bad = False
    print(f"gx-runde-eval: {a.round}")
    print(f"answers: {', '.join(s.tool + (' ' + s.args['view'] if 'view' in s.args else '') for s in rd.sections)}; journal {len(rd.events)} lines; Georg {len(rd.georg)} lines")
    p = rd.proto()
    print("== the start at boot, stage by stage (the measurement's comparison)")
    if p is None:
        print("no protocol view: the stages are not compared")
    else:
        print(f"the protocol view begins at round line {p.offset + 1}; its lines L<n> below count from there")
        fake_path = a.fake or os.path.join(root, "host/tests/gx/fixtures/gpu-messung-fake.txt")
        fake = Proto(fake_path) if os.path.isfile(fake_path) else None
        for _, words, ok in evaluate_stages(p, root, fake):
            print(words)
            bad |= not ok
        if p.stops:
            n, who, t = p.stops[0]
            print(f"stopped at {who} (L{n}): {t}")
        if p.end is None:
            print(f"NO END LINE in the protocol view {p.hung()}")
            bad = True
    print("== section 7 (plan/spec/gpu-rdna4.md)")
    keys = spec_keys(root)
    count = dict.fromkeys(["confirmed", "confirmed in part", "refuted", "not reached"], 0)
    for key, title in keys:
        try:
            r = verdict(key, rd, p)
        except Exception as e:  # noqa: BLE001 - a broken check is this script's error, never a verdict
            print(f"{key:20} EVALUATOR ERROR {type(e).__name__}: {e}")
            bad = True
            continue
        if r is None:
            print(f"{key:20} NO CHECK in this script for this row: {title}")
            bad = True
            continue
        word = WORDS[r[0]]
        count[word] += 1
        bad |= word == "refuted"
        print(f"{key:20} {word:17} {r[1]}")
    names = [k for k, _ in keys]
    for key in CHECKS:
        if key not in names:
            print(f"{key:20} a check of this script that is no row of section 7")
            bad = True
    print(f"== {count['confirmed']} confirmed, {count['confirmed in part']} confirmed in part, {count['refuted']} refuted, {count['not reached']} not reached")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())

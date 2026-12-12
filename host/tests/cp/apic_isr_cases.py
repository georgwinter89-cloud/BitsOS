#!/usr/bin/env python3
"""cp/40's judgement of the ISR on made-up 'info lapic' text, before the boot: a vector in service in one sample
only (the timer's handler caught before its EOI) is no fault; one in service in every sample is.
usage: apic_isr_cases.py; exit status 1 if a case is judged wrong."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from apic_check import left_in_service  # noqa: E402


def sample(isr):
    return f"=== info lapic\nSPIV     0x000001ff\nISR      {isr}\nIRR      (none)\n"


CASES = [
    ("the timer caught once", sample("240") + sample("(none)") + sample("(none)"), (3, set())),
    ("a vector left in service", sample("240") + sample("240") + sample("240"), (3, {"240"})),
    ("one of two vectors left", sample("48 240") + sample("48") + sample("48 240"), (3, {"48"})),
    ("two samples only", sample("(none)") + sample("(none)"), (2, set())),
]


def main():
    bad = 0
    for what, mon, want in CASES:
        got = left_in_service(mon)
        ok = got == want
        print(("ok   " if ok else "FAIL ") + f"ISR cases: {what}: {got}" + ("" if ok else f", want {want}"))
        bad += not ok
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())

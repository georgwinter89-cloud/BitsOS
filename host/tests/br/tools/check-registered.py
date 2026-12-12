#!/usr/bin/env python3
"""BR-1: tie the forecast's "not registered in V2" list to V2's syscall registrations.

usage: check-registered.py ROOT [PROGRAM REF_DIR EXPECTED REF...]
With the extra arguments (WN-0, host/tests/wn/15-registered.sh) another program's recordings are checked the same
way: PROGRAM names it in the messages, EXPECTED is its comma-separated list of calls V2 leaves unregistered.
Reads the syscall names Brave called (the "syscalls by count" table of host/tests/br/ref/br1-{local,net}.txt) and
every registration in crates/*/src (syscall!, syscall_nr!, fs_call!, sock_call!, both the uapi-name and the
number + "name" forms). Fails (exit 1) when a name Brave calls is unregistered but not in EXPECTED (a registration
the notes rely on went missing), or when the scan finds implausibly few registrations (the pattern broke).
A name of EXPECTED that is registered by now only prints a hint to update the list in plan/spec/programs.md §1.1.
BR-6b: br6-sandbox.txt is the same run with Chromium's own sandbox on (no --no-sandbox); the namespace calls of
SANDBOX_CALLS it makes are listed as registered, and one without a registration fails.
"""
import pathlib
import re
import sys

# plan/spec/programs.md §1.1, the syscalls Brave calls that V2 does not register.
# pkey_alloc and pkey_mprotect are registered since INT-W10 (BR-3 CR 4), the xattr family since INT-W32a (GM-2a CR 5).
EXPECTED = {"rseq", "landlock_create_ruleset"}
REFS = ("br1-local.txt", "br1-net.txt", "br6-sandbox.txt")
# The calls only the sandbox makes (SX-1 seccomp, SX-2 namespaces and chroot), host strace of br6-sandbox.txt.
SANDBOX_CALLS = {"unshare", "chroot", "seccomp", "capset"}
BY_NAME = re.compile(r"\b(?:syscall|fs_call|sock_call|sock_recorded)!\(\s*([A-Z][A-Za-z0-9_]*)\s*,")
BY_NR = re.compile(r"\b(?:syscall_nr|fs_call|sock_call|mount_call)!\(\s*[^,()]+,\s*\"([a-z0-9_]+)\"")


def registered(root):
    names = set()
    for f in (root / "crates").glob("**/src/**/*.rs"):
        text = f.read_text(errors="replace")
        names.update(m.lower() for m in BY_NAME.findall(text))
        names.update(BY_NR.findall(text))
    return names


def used(ref):
    names, on = set(), False
    for line in ref.read_text().splitlines():
        if line.startswith("## "):
            on = line == "## syscalls by count"
            continue
        parts = line.split()
        if on and len(parts) == 2 and parts[0].isdigit():
            names.add(parts[1])
    return names


def main():
    root = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve()
    program, ref_dir, expected, refs = "Brave", root / "host/tests/br/ref", EXPECTED, REFS
    if len(sys.argv) > 2:
        if len(sys.argv) < 6:
            print("usage: check-registered.py ROOT [PROGRAM REF_DIR EXPECTED REF...]")
            return 1
        program, ref_dir = sys.argv[2], root / sys.argv[3]
        expected, refs = set(filter(None, sys.argv[4].split(","))), tuple(sys.argv[5:])
    reg = registered(root)
    bad = False
    if len(reg) < 150:
        print(f"FAIL: only {len(reg)} registrations found; the scan pattern no longer matches the macros")
        return 1
    missing_all = set()
    for name in refs:
        calls = used(ref_dir / name)
        if not calls:
            print(f"FAIL: no syscall table in {name}")
            return 1
        missing = calls - reg
        missing_all |= missing
        print(f"{name}: {len(calls)} syscalls, unregistered: {' '.join(sorted(missing)) or '-'}")
        if name == "br6-sandbox.txt":
            sb = sorted(calls & SANDBOX_CALLS)
            print(f"{name}: sandbox calls registered: {' '.join(n for n in sb if n in reg) or '-'}")
            for n in sorted(set(sb) - reg):
                print(f"FAIL: {n} is called by Brave's sandbox (BR-6) but has no registration")
                bad = True
        for n in sorted(missing - expected):
            print(f"FAIL: {n} is called by {program} and the notes count it as registered, but no registration found")
            bad = True
    for n in sorted(expected - missing_all):
        print(f"note: {n} is registered now; update the list in plan/spec/programs.md")
    print(f"{len(reg)} registered names scanned")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())

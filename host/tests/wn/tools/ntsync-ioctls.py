#!/usr/bin/env python3
"""WN-1: the ntsync ioctls Wine uses are V2's (crates/syscall/src/ntsync.rs, Linux's include/uapi/linux/ntsync.h).

usage: ntsync-ioctls.py ROOT STAGE
Two sources of what Wine uses: the request numbers compiled into the staged ntdll.so and wineserver (objdump's
immediates of type 'N', numbers 0x80..0x8d), and the names strace gave the requests in WN-0's recordings
(host/tests/wn/ref/wn0-*.txt, "## ioctls by count"). Every one must be a constant of V2's ntsync.rs with the same
number. Exit 1 when one is not, or when either source finds none (the pattern broke)."""
import pathlib
import re
import subprocess
import sys

CONST = re.compile(r"pub const (NTSYNC_IOC_[A-Z_]+): u32 = ioc\((W|R|WR), (0x[0-9a-f]+), ([^)]+)\);")
DIRS = {"W": 1, "R": 2, "WR": 3}


def v2_consts(root):
    src = (root / "crates/syscall/src/ntsync.rs").read_text()
    wait = int(re.search(r"pub const WAIT_ARGS: usize = (\d+);", src).group(1))
    out = {}
    for name, d, nr, size in CONST.findall(src):
        size = wait if size.startswith("WAIT_ARGS") else int(size, 0)
        out[(DIRS[d] << 30) | (size << 16) | (ord("N") << 8) | int(nr, 16)] = name
    return out


def compiled(stage):
    found = {}
    for rel in ("lib/wine/x86_64-unix/ntdll.so", "bin/wineserver"):
        dis = subprocess.run(["objdump", "-d", "--no-show-raw-insn", str(stage / rel)], capture_output=True, text=True, check=True).stdout
        for imm in re.findall(r"\$0x([0-9a-f]{8})\b", dis):
            v = int(imm, 16)
            if (v >> 8) & 0xFF == ord("N") and 0x80 <= v & 0xFF <= 0x8D and v >> 30:
                found.setdefault(v, set()).add(rel)
    return found


def recorded(root):
    names = set()
    for ref in sorted((root / "host/tests/wn/ref").glob("wn0-*.txt")):
        on = False
        for line in ref.read_text().splitlines():
            if line.startswith("## "):
                on = line == "## ioctls by count"
                continue
            parts = line.split()
            if on and len(parts) == 2 and parts[1].startswith("NTSYNC_IOC_"):
                names.add(parts[1])
    return names


def main():
    root, stage = pathlib.Path(sys.argv[1]).resolve(), pathlib.Path(sys.argv[2])
    v2 = v2_consts(root)
    if len(v2) != 14:
        print(f"FAIL: {len(v2)} ntsync constants read from crates/syscall/src/ntsync.rs, Linux has 14")
        return 1
    bad = False
    comp, rec = compiled(stage), recorded(root)
    if not comp or not rec:
        print(f"FAIL: no ntsync request found in Wine's binaries ({len(comp)}) or in WN-0's recordings ({len(rec)})")
        return 1
    for v, where in sorted(comp.items()):
        name = v2.get(v)
        print(f"{'ok  ' if name else 'FAIL'} {v:#010x} {name or 'not a V2 constant'} ({', '.join(sorted(where))})")
        bad |= name is None
    for n in sorted(rec):
        ok = n in v2.values()
        print(f"{'ok  ' if ok else 'FAIL'} {n} (called in WN-0's recordings)")
        bad |= not ok
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Wave 47, item MS: what programs asked of the card's uAPI, in kinds, for amdgpu's host test tests/drm_trace.rs.

  gx-trace-drm.py load <trace-load.txt[.zst]> <drm-load.txt>      Linux's load trace of the RX 9070 XT (kwin's session)
  gx-trace-drm.py mesa <drm-mesa.txt> <drmtrace file>...          radeonsi's own calls on the fake card (drmtrace.c)

The load trace holds no ioctl arguments, only the kernel's view after its rewrite (amdgpu_trace.h): a user object's
`amdgpu_bo_create` (amdgpu_object.c:741) has `type` (TTM's place: 0 system, 1 GTT, 2 VRAM), `preferred` and
`allowed` domains and, under the label `visible`, the object's flags, which for every GEM_CREATE carry Linux's
VRAM_CLEARED and VRAM_WIPE_ON_RELEASE (0x208, amdgpu_gem.c:455 and :180); `amdgpu_vm_bo_map` (amdgpu_vm.c:1823) has
the VA ioctl's AMDGPU_VM_PAGE_* flags; `amdgpu_cs_ioctl` (amdgpu_cs.c:1374) the job's ring and its IB count. A
drmtrace file holds the program's arguments: GEM_CREATE's domains and flags (and its answer), GEM_VA's operation and
flags, each CS's IB chunks (ip, ring). So the two files are compared by kind, never line by line or in order: the
load trace is kwin's session, not radeonsi's programs.

drm-load.txt: `create TYPE PREFERRED ALLOWED FLAGS COUNT` (GEM_CREATE's objects only: both of Linux's flags, no\nflag GEM_CREATE refuses), `map FLAGS COUNT`,
`cs RING IBS COUNT`, every number in hex but COUNT. drm-mesa.txt: `create DOMAINS FLAGS ERRNO`, `map FLAGS`,
`cs IP RING IBS`, each kind once (a set: how many depends on how long the program ran). Anything that does not
fit stops the run with one plain line and writes nothing."""
import collections
import os
import re
import subprocess
import sys

sys.dont_write_bytecode = True
ME = "host/gaming-pc/gx-trace-drm.py"
LINE = re.compile(r"^\s*(?P<thread>.+?)\s+\[\d+\]\s+\S+\s+[\d.]+:\s+(?P<event>\w+):\s*(?P<rest>.*)$")
USER = 0x208
# AMDGPU_GEM_CREATE_SETTABLE_MASK (amdgpu_gem.h:76-88): an object with another flag is the kernel's own (0x20,
# VRAM_CONTIGUOUS: a KMS dumb buffer, amdgpu_mode_dumb_create), not a GEM_CREATE.
SETTABLE = 0x1F6CF
GEM_CREATE, GEM_VA, CS = 0x40, 0x48, 0x44
VA_MAP = 1


def stop(why):
    print(f"gx-trace-drm: {why}", file=sys.stderr)
    sys.exit(1)


def fields(rest):
    return dict(re.findall(r"(\w+)[=:]\s*(0x[0-9a-fA-F]+|[^\s,]+)", rest))


def read(path):
    if path.endswith(".zst"):
        out = subprocess.run(["zstd", "-dc", path], stdout=subprocess.PIPE, check=True).stdout
        return out.decode("utf-8", "replace").splitlines()
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read().splitlines()


def load(trace, out):
    creates, maps, cs = collections.Counter(), collections.Counter(), collections.Counter()
    for n, l in enumerate(read(trace), 1):
        m = LINE.match(l)
        if not m:
            continue
        ev, f = m.group("event"), fields(m.group("rest"))
        try:
            if ev == "amdgpu_bo_create":
                flags = int(f["visible"])
                if flags & USER == USER and flags & ~SETTABLE == 0:
                    creates[(int(f["type"]), int(f["preferred"]), int(f["allowed"]), flags)] += 1
            elif ev == "amdgpu_vm_bo_map":
                maps[int(f["flags"], 16)] += 1
            elif ev == "amdgpu_cs_ioctl":
                cs[(re.sub(r"\.\d+$", "", f["ring_name"]).split("_")[0], int(f["num_ibs"]))] += 1
        except (KeyError, ValueError) as e:
            stop(f"raw line {n}: {ev} without its fields ({e})")
    if not creates or not maps or not cs:
        stop("the trace has no user object, no mapping or no CS")
    lines = [f"# {ME} load {trace}: Linux 7.3.1's view of kwin's session on the RX 9070 XT (18.11.)"]
    lines += [f"create {t:x} {p:x} {a:x} {fl:x} {c}" for (t, p, a, fl), c in sorted(creates.items())]
    lines += [f"map {fl:x} {c}" for fl, c in sorted(maps.items())]
    lines += [f"cs {r} {i:x} {c}" for (r, i), c in sorted(cs.items())]
    write(out, lines)


def mesa(out, traces):
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "tests", "gm", "tools"))
    import drmtrace
    seen = set()
    for t in traces:
        recs = drmtrace.parse(open(t, errors="replace").read())
        if drmtrace.damaged(recs):
            stop(f"{t}: damaged lines {drmtrace.damaged(recs)[:3]}")
        for r in recs:
            if r["kind"] != "I":
                continue
            if r["nr"] == GEM_CREATE and len(r["in"]) >= 32:
                dom, flags = int.from_bytes(r["in"][16:24], "little"), int.from_bytes(r["in"][24:32], "little")
                seen.add(f"create {dom:x} {flags:x} {r['errno'] if r['ret'] else 0}")
            elif r["nr"] == GEM_VA and len(r["in"]) >= 16 and int.from_bytes(r["in"][8:12], "little") == VA_MAP:
                seen.add(f"map {int.from_bytes(r['in'][12:16], 'little'):x}")
            elif r["nr"] == CS:
                ibs = [f for k, f in r["p"] if k == "ib"]
                if not ibs:
                    stop(f"{t}: CS {r['seq']} without its IB records")
                for ip, ring in sorted({(int(f["ip"]), int(f["ring"])) for f in ibs}):
                    n = sum(1 for f in ibs if (int(f["ip"]), int(f["ring"])) == (ip, ring))
                    seen.add(f"cs {ip:x} {ring:x} {n:x}")
    if not any(s.startswith("create") for s in seen) or not any(s.startswith("cs") for s in seen):
        stop("the traces have no GEM_CREATE or no CS")
    write(out, [f"# {ME} mesa: radeonsi's (Mesa 26.2.6) calls on the fake RX 9070 XT, host/tests/gx/40-mesa-day-one.sh"] + sorted(seen))


def write(out, lines):
    with open(out, "w") as f:
        f.write("\n".join(lines) + "\n")


def main():
    a = sys.argv[1:]
    if len(a) == 3 and a[0] == "load":
        load(a[1], a[2])
    elif len(a) >= 3 and a[0] == "mesa":
        mesa(a[1], a[2:])
    else:
        stop("usage: gx-trace-drm.py load <trace-load.txt[.zst]> <drm-load.txt> | mesa <drm-mesa.txt> <drmtrace file>...")


main()

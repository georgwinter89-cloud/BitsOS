#!/usr/bin/env python3
"""Wave 47 (MS) scenario client (40-mesa-day-one.sh): libdrm and radeonsi against the fake RX 9070 XT, over MCP.

Usage: v2_mesa_day1.py <mcp host port> <token> <run dir> <fixtures dir>
Steps, each a check of what cannot be seen on a screen:
  up      ktest gx.rdna4.ms.up: the fake card up on renderD128 (the chain, the job half, the backend, the proof).
  node    /dev/dri/renderD128 is 226:128; sysfs says 1002:7550 rev c0, subsystem 148c:2435, at 0000:04:00.0.
  info    libdrm-info: every Q line is Linux's of 5.11. (9070xt-info.txt) but the declared rows (DEV_INFO's 440 of
          448 bytes, no copy ring for programs, VCN and JPEG without rings, GTT's usable part); the G lines are
          what libdrm 2.4.134 derives from Linux's DEV_INFO, GB_ADDR_CONFIG 0x08200545; the marketing name.
  bo, cs  libdrm-bo and libdrm-cs answer line for line as on CachyOS (libdrm-bo.txt, libdrm-cs.txt), but for
          cs.c's wait on a DMA fence: no copy ring for programs, so no DMA entity (NO_COPY_RING).
  eglinfo eglinfo -B under drmtrace: radeonsi on the card's node, the renderer named as amdgpu.ids names
          (0x7550, 0xc0) with gfx1201; every INFO answer as in info; HW_IP_COUNT of every type as Linux's.
  gears   peglgears (surfaceless) under drmtrace: its command submissions reach the job half and end (the fake
          runs no shader: nothing is drawn, the jobs' fences signal); it ends with exit 0.
  kernel  from eglinfo on (libdrm's tests make refused calls on purpose): no drm ioctl the kernel did not know, no
          refused CS, no INFO query or register refused, no job hang or fault (serial log).
  down    ktest gx.rdna4.ms.down: everything given back, no job held, the card not hung, the node removed.
Writes <run dir>/drm-mesa.txt (the kinds of GEM_CREATE, GEM_VA and CS radeonsi made: gx-trace-drm.py mesa) and
compares it with the committed crates/drivers/amdgpu/tests/data/drm-mesa.txt. Exit 0 = green."""
import base64
import http.client
import json
import os
import re
import struct
import subprocess
import sys
import time

sys.dont_write_bytecode = True
PORT, TOKEN, RUN, FIX = int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
sys.path.insert(0, os.path.join(ROOT, "host", "tests", "gm", "tools"))
import drmtrace  # noqa: E402
sys.path.insert(0, __import__("os").path.join(__import__("os").path.dirname(__import__("os").path.abspath(__file__)), "..", "lib"))
import mcp_tls  # noqa: E402

T = "/boot/BITSOS2/mesa"
G = "/boot/BITSOS2/gxms"
WORK = "/tmp/gxms"
ENV = {"PATH": "/bin:/usr/bin:/boot/BITSOS2/bin", "HOME": f"{WORK}/home", "XDG_RUNTIME_DIR": f"{WORK}/xdg"}
# Linux's GTT on the Gaming-PC and what it had pinned (the rig's GTT is as large; ktests_rdna4gd's GTT_TOTAL).
GTT_TOTAL, LINUX_GTT_PINNED = 0x5_d7ed_0000, 0xbd_c000
AMDGPU_INFO = {"DEV_INFO": 0x16, "HW_IP_INFO": 0x2, "MEMORY": 0x19, "VRAM_GTT": 0x14}
DMA, VCN_ENC, VCN_JPEG = 2, 7, 8
AVAILABLE_RINGS = 24
next_id = 0


def need(cond, what, detail=""):
    if not cond:
        raise SystemExit(f"RED: {what}\n{str(detail)[-4000:]}")
    print(f"ok: {what}", flush=True)


def rpc(c, method, params=None):
    global next_id
    next_id += 1
    body = {"jsonrpc": "2.0", "id": next_id, "method": method, "params": params or {}}
    c.request("POST", "/mcp", json.dumps(body), {"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"})
    r = c.getresponse()
    data = r.read()
    if r.status != 200:
        raise ValueError(f"{method}: HTTP {r.status} {data[:200]}")
    return json.loads(data)


def connect(wait_s):
    end = time.time() + wait_s
    while True:
        try:
            c = mcp_tls.Qemu("127.0.0.1", PORT, timeout=900)
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "ms47", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if time.time() > end:
                raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{PORT}: {e}")
            time.sleep(2)


def call(c, name, args=None):
    j = rpc(c, "tools/call", {"name": name, "arguments": args or {}})
    if "error" in j:
        return True, f"rpc error {j['error']}"
    r = j["result"]
    return r["isError"], "\n".join(i.get("text", "") for i in r["content"] if i["type"] == "text")


def run(c, path, args, env=None, timeout_ms=600000):
    """A program to its end: `run`, then `output` while it still runs (shaders compile on QEMU's CPU)."""
    _, text = call(c, "run", {"path": path, "args": args, "env": env or ENV, "timeout_ms": timeout_ms})
    m = re.search(r"\(call (\d+)\)", text)
    while m and not re.search(r"ended: ", text):
        time.sleep(5)
        _, more = call(c, "output", {"call": int(m.group(1))})
        text += "\n" + more
    return text


def ended(text):
    m = re.search(r"ended: (exit|signal) (\d+)", text)
    return (m.group(1), int(m.group(2))) if m else None


def stdout(text):
    m = re.search(r"--- stdout \(\d+ bytes\) ---\n(.*?)--- stderr", text, re.S)
    return m.group(1) if m else ""


def sh(c, script):
    return stdout(run(c, "/bin/sh", ["-c", script], timeout_ms=60000))


def ktest(c, name):
    err, text = call(c, "ktest", {"filter": name})
    need(not err and f"ok {name}" in text, f"ktest {name}", text)
    with open(os.path.join(RUN, "ktest.txt"), "a") as f:
        f.write(f"KTEST ok {name} (checked by this script)\n")


def fetch(c, path):
    out, off = b"", 0
    while True:
        err, text = call(c, "read_file", {"path": path, "offset": off, "length": 2 << 20})
        if err:
            need(not out, f"read_file {path} goes on at offset {off}", text)
            return None
        j = json.loads(text)
        piece = j["text"].encode() if "text" in j else base64.b64decode(j["data"])
        out += piece
        if j.get("eof", True):
            return out.decode("utf-8", "replace")
        off = int(j.get("next_offset", off + len(piece)))


def fixture_q():
    """{(query, args): bytes} of Linux's answers on 5.11."""
    out = {}
    for l in open(os.path.join(FIX, "9070xt-info.txt")):
        m = re.match(r"Q (0x[0-9a-f]+) a=([\d,]+) sz=\d+:([0-9a-f]*)$", l.strip())
        if m:
            out[(int(m.group(1), 16), tuple(int(x) for x in m.group(2).split(",")))] = bytes.fromhex(m.group(3))
    return out


def u32(b, at):
    return struct.unpack_from("<I", b, at)[0]


def u64(b, at):
    return struct.unpack_from("<Q", b, at)[0]


def same_as_linux(q, a, got, want):
    """None when `got` is Linux's answer up to the declared rows of spec section 7 (gx.rdna4.gd.info's rules), else
    why not."""
    if q == AMDGPU_INFO["DEV_INFO"]:
        return None if got[:440] == want[:440] else f"DEV_INFO differs at byte {next(i for i in range(440) if got[i] != want[i])}"
    if q == AMDGPU_INFO["HW_IP_INFO"] and a[0] == DMA:
        ok = got[:AVAILABLE_RINGS] == want[:AVAILABLE_RINGS] and got[AVAILABLE_RINGS + 4:] == want[AVAILABLE_RINGS + 4:]
        return None if ok and u32(got, AVAILABLE_RINGS) == 0 and u32(want, AVAILABLE_RINGS) == 3 else f"DMA {got.hex()}"
    if q == AMDGPU_INFO["HW_IP_INFO"] and a[0] in (VCN_ENC, VCN_JPEG):
        ok = got[:AVAILABLE_RINGS] == want[:AVAILABLE_RINGS] and u32(got, AVAILABLE_RINGS) == 0 and u32(want, AVAILABLE_RINGS) == 1
        return None if ok else f"HW_IP {a[0]} {got.hex()}"
    if q == AMDGPU_INFO["MEMORY"]:
        ok = all(got[o:o + 8] == want[o:o + 8] for o in (0, 32, 64)) and u64(got, 72) == GTT_TOTAL and u64(want, 72) == GTT_TOTAL - LINUX_GTT_PINNED
        return None if ok else f"MEMORY {got.hex()}"
    if q == AMDGPU_INFO["VRAM_GTT"]:
        ok = u64(got, 16) == GTT_TOTAL and u64(want, 16) == GTT_TOTAL - LINUX_GTT_PINNED
        return None if ok else f"VRAM_GTT {got.hex()}"
    return None if got == want else f"{got.hex()}, Linux {want.hex()}"


def g_lines(dev):
    """What libdrm 2.4.134's amdgpu_query_gpu_info_init derives from DEV_INFO (amdgpu_gpu_info.c:160-216), with
    GB_ADDR_CONFIG read at 0x263e, as info.c prints it."""
    f = {n: u32(dev, o) for n, o in (("asic", 0), ("rev", 4), ("ext", 8), ("pci", 12), ("fam", 16), ("se", 20), ("sa", 24),
                                     ("freq", 28), ("rbmask", 120), ("rb", 124), ("ctx", 128), ("ce", 172), ("vt", 176),
                                     ("vbw", 180), ("vce", 184))}
    return [f"G asic_id={f['asic']:#x} chip_rev={f['rev']:#x} chip_external_rev={f['ext']:#x} family_id={f['fam']} pci_rev_id={f['pci']:#x}",
            f"G ids_flags={u64(dev, 136):#x} max_engine_clk={u64(dev, 32)} max_memory_clk={u64(dev, 40)} gpu_counter_freq={f['freq']}",
            f"G num_shader_engines={f['se']} num_shader_arrays_per_engine={f['sa']} rb_pipes={f['rb']} enabled_rb_pipes_mask={f['rbmask']:#x} num_hw_gfx_contexts={f['ctx']}",
            f"G vram_type={f['vt']} vram_bit_width={f['vbw']} ce_ram_size={f['ce']} vce_harvest_config={f['vce']} gb_addr_cfg=0x8200545"]


def step_node(c):
    t = sh(c, "ls -l /dev/dri/renderD128; d=/sys/class/drm/renderD128/device; for f in vendor device revision "
              "subsystem_vendor subsystem_device; do echo \"$f $(cat $d/$f)\"; done; cat $d/uevent")
    open(os.path.join(RUN, "node.txt"), "w").write(t)
    need(re.search(r"^c\S+ .* 226, +128 .*renderD128$", t, re.M) is not None, "renderD128 is the character device 226:128", t)
    for k, v in (("vendor", "0x1002"), ("device", "0x7550"), ("revision", "0xc0"), ("subsystem_vendor", "0x148c"), ("subsystem_device", "0x2435")):
        need(f"{k} {v}\n" in t, f"sysfs {k} is {v}", t)
    need("PCI_SLOT_NAME=0000:04:00.0" in t and "DRIVER=amdgpu" in t, "the node's device is 0000:04:00.0 with the driver amdgpu", t)


# libdrm finds amdgpu.ids in the Mesa tree, as the tree's `run` tells it (V2 has no /usr/share).
IDS = dict(ENV, AMDGPU_ASIC_ID_TABLE_PATHS=f"{T}/share/libdrm")


def step_info(c, want):
    text = run(c, f"{G}/libdrm-info", [], IDS, timeout_ms=120000)
    open(os.path.join(RUN, "libdrm-info.out"), "w").write(text)
    out = stdout(text)
    need(ended(text) == ("exit", 0), "libdrm-info ends with exit 0", text)
    need("amdgpu_device_initialize: 0 (DRM 3.64)" in out, "the device opens as Linux 7.3.1's amdgpu 3.64", out)
    got = {}
    for l in out.splitlines():
        m = re.match(r"Q (0x[0-9a-f]+) a=([\d,]+) sz=\d+:([0-9a-f]*)$", l)
        if m:
            got[(int(m.group(1), 16), tuple(int(x) for x in m.group(2).split(",")))] = bytes.fromhex(m.group(3))
    need(set(got) == set(want), f"libdrm asked Linux's {len(want)} queries", sorted(set(got) ^ set(want)))
    bad = {k: why for k in want if (why := same_as_linux(k[0], k[1], got[k], want[k]))}
    need(not bad, "every INFO answer is Linux's but the declared rows", bad)
    glines = [l for l in out.splitlines() if l.startswith("G ")]
    need(glines == g_lines(want[(0x16, (0, 0, 0, 0))]), "amdgpu_query_gpu_info derives Linux's values", "\n".join(glines))
    need("marketing name: AMD Radeon RX 9070 XT" in out, "libdrm names the card from amdgpu.ids", out)


# The declared answers of a card that offers programs no copy ring (cardinfo::PROGRAM_COPY_JOBS until Georg answered
# row job-sdma-priv-hang): cs.c waits for all of a GFX fence and one of DMA ring 1, which needs DMA's entity, and
# Linux 7.3.1 makes none for an IP without a ready ring either (amdgpu_ctx.c:242, EINVAL). CachyOS's card runs both
# copy rings, so its transcript has the wait pass. (CachyOS's line, ours.)
NO_COPY_RING = {"libdrm-cs.txt": [("amdgpu_cs_wait_fences all: 0", "amdgpu_cs_wait_fences all: -22"), ("status 1", "status 0"),
                                  ("libdrm-cs: ok", "libdrm-cs: errors")]}


def declared(fixture, ref):
    """The fixture with the declared lines of this card put in, each once and in order, from the top."""
    lines, at = ref.splitlines(), 0
    for theirs, ours in NO_COPY_RING.get(fixture, []):
        i = lines.index(theirs, at)
        lines[i], at = ours, i + 1
    return "\n".join(lines) + "\n"


def step_libdrm(c, prog, fixture):
    text = run(c, f"{G}/{prog}", [], IDS, timeout_ms=120000)
    open(os.path.join(RUN, f"{prog}.out"), "w").write(text)
    out = stdout(text)
    ref = declared(fixture, open(os.path.join(FIX, fixture)).read())
    diff = [f"line {i + 1}: {a!r} (CachyOS {b!r})" for i, (a, b) in enumerate(zip(out.splitlines(), ref.splitlines())) if a != b]
    need(not diff and len(out.splitlines()) == len(ref.splitlines()), f"{prog} answers line for line as on CachyOS ({fixture}), the declared lines of no copy ring apart",
         "\n".join(diff[:10]) or f"{len(out.splitlines())} lines, CachyOS {len(ref.splitlines())}")


def mesa(c, prog, args, tag, timeout_ms=1200000, extra=None):
    env = dict(ENV, LD_PRELOAD=f"{G}/drmtrace.so", DRMTRACE_FILE=f"{WORK}/trace-{tag}-%p.txt", **(extra or {}))
    text = run(c, "/bin/sh", [f"{T}/run", prog, *args], env, timeout_ms)
    open(os.path.join(RUN, f"{tag}.out"), "w").write(text)
    return text


def trace_of(c, tag):
    """The biggest trace of a program run (the shell leaves an empty one), parsed and saved."""
    names = sh(c, f"ls -S {WORK}/trace-{tag}-[0-9]*.txt 2>/dev/null | head -1").split()
    path = next((n for n in names if n.startswith(WORK)), None)
    text = fetch(c, path) if path else None
    need(bool(text), f"{tag} left a DRM trace", names)
    p = os.path.join(RUN, f"trace-{tag}.txt")
    open(p, "w").write(text)
    recs = drmtrace.parse(text)
    need(not drmtrace.damaged(recs), f"{tag}'s trace reads whole", drmtrace.damaged(recs))
    return p, recs


def info_in_trace(recs, want, tag):
    asked = drmtrace.info_answers(recs)
    bad = {}
    for (q, *a), b in asked.items():
        k = (q, tuple(a))
        if k in want and (why := same_as_linux(q, k[1], b, want[k])):
            bad[k] = why
    need(asked and not bad, f"{tag}: every INFO answer radeonsi got that Linux's capture has is Linux's", bad)


# HW_IP_COUNT as Linux 7.3.1 answers it on this card (amdgpu_kms.c:705-776): GFX, COMPUTE, two SDMA instances, no
# UVD, VCE or UVD_ENC block (EINVAL), one VCN instance for VCN_DEC and VCN_ENC, one JPEG ring, no VPE (EINVAL).
IP_COUNT = [1, 1, 2, None, None, None, 1, 1, 1, None]


def ip_counts(recs, tag):
    got = {}
    for r in recs:
        if r["kind"] == "I" and r["nr"] == 0x45 and len(r["in"]) >= 20 and struct.unpack_from("<I", r["in"], 12)[0] == 0x3:
            t = struct.unpack_from("<I", r["in"], 16)[0]
            data = [f["data"] for k, f in r["p"] if k == "info" and "data" in f]
            got[t] = struct.unpack("<I", bytes.fromhex(data[0])[:4])[0] if r["ret"] == 0 and data else ("errno", r["errno"])
    want = {t: (n if n is not None else ("errno", 22)) for t, n in enumerate(IP_COUNT)}
    need(got == want, f"{tag}: HW_IP_COUNT of every type is Linux's (instances, EINVAL without a block)", got)


def step_eglinfo(c, want):
    """eglinfo's exit status is the number of platforms that failed: three here. GBM's default display opens
    /dev/dri/card0 (Mesa's platform_drm), and the card's node is a render node until the full display (wave 48);
    Wayland and X11 have no compositor in this boot. Surfaceless and the device platform reach the card."""
    text = mesa(c, "eglinfo", ["-B"], "eglinfo")
    out = stdout(text)
    listed = [(b.split(":")[0].strip(), b) for b in re.split(r"\n\n(?=\S)", out) if ":" in b]
    # The device platform lists each EGL device as "Device #n:" and its "Platform Device platform:" block after it.
    blocks = {name: b for name, b in reversed(listed)}
    failed = sorted(p for p, b in blocks.items() if "eglInitialize failed" in b)
    need(failed == ["GBM platform", "Wayland platform", "X11 platform"], "eglinfo -B: only GBM (no primary node), Wayland and X11 (no compositor) fail", out)
    need(ended(text) == ("exit", 3), "eglinfo -B ends with exit 3, its count of failed platforms", text)
    for p in ("Surfaceless platform", "Platform Device platform"):
        r = re.search(r"OpenGL core profile renderer: (.*)", blocks.get(p, ""))
        need(r is not None and r.group(1).startswith("AMD Radeon RX 9070 XT (radeonsi, gfx1201, ") and "DRM 3.64" in r.group(1),
             f"{p} (device 0 for the device platform): the renderer is radeonsi on the RX 9070 XT, gfx1201, DRM 3.64 (amdgpu.ids for 0x7550 rev 0xc0)", blocks.get(p, out))
    _, recs = trace_of(c, "eglinfo")
    info_in_trace(recs, want, "eglinfo")
    ip_counts(recs, "eglinfo")
    return recs


def step_gears(c, want):
    # EGL's default display would be X11's or Wayland's; bitscomp uses the surfaceless platform as well.
    text = mesa(c, "peglgears", [], "gears", extra={"EGL_PLATFORM": "surfaceless"})
    _, recs = trace_of(c, "gears")
    info_in_trace(recs, want, "peglgears")
    cs = [r for r in recs if r["kind"] == "I" and r["nr"] == 0x44]
    need(cs, f"peglgears made command submissions ({len(cs)})", text)
    failed = [(r["seq"], r["errno"]) for r in cs if r["ret"] != 0]
    need(not failed, "every CS of peglgears was taken", failed[:10])
    need(ended(text) == ("exit", 0), "peglgears ends with exit 0 (its jobs ended: the fake runs no shader)", text)
    return recs


def serial_at():
    """Where the serial log ends now: the kernel checks look at what Mesa's programs made only (libdrm's tests make
    refused calls on purpose)."""
    return os.path.getsize(os.path.join(RUN, "serial.log"))


def step_kernel(log, start):
    with open(log, "rb") as f:
        f.seek(start)
        t = f.read().decode("utf-8", "replace")
    for pat, what in ((r"drm \S*ioctl\.unsupported[^\n]*", "no drm ioctl the kernel does not know"),
                      (r"drm \S*ioctl\.invalid[^\n]*", "no drm ioctl number the kernel calls invalid"),
                      (r"drm \S*(?:info\.unknown_query|ctx\.unknown_op|info\.mmr_refused)[^\n]*", "no INFO query, context op or register the kernel refused"),
                      (r"drm \S*cs\.refused[^\n]*", "no refused command submission"),
                      (r"gx \S*rdna4\.(?:jobs?_hang|hang|fault)\S*[^\n]*", "no job hung or faulted on the fake card"),
                      (r"gx \S*rdna4\.ms\.\S+[^\n]*(?:no_pages|not_adopted)", "every VRAM object got the pages programs map")):
        hits = re.findall(pat, t)
        need(not hits, what, "\n".join(sorted(set(hits))[:10]))


def kinds(paths):
    out = os.path.join(RUN, "drm-mesa.txt")
    subprocess.run([sys.executable, "-I", os.path.join(ROOT, "host", "gaming-pc", "gx-trace-drm.py"), "mesa", out, *paths], check=True)
    mine = open(out).read()
    ref = open(os.path.join(ROOT, "crates", "drivers", "amdgpu", "tests", "data", "drm-mesa.txt")).read()
    need(mine == ref, "radeonsi's kinds of GEM_CREATE, GEM_VA and CS are the committed fixture's (drm-mesa.txt)",
         "\n".join(l for l in mine.splitlines() if l not in ref.splitlines()))


def main():
    c = connect(400)
    ktest(c, "gx.rdna4.ms.up")
    try:
        programs(c)
    except SystemExit:
        # What the fake card says about the run that went wrong (its refusals, the job half's rings).
        print(call(c, "ktest", {"filter": "gx.rdna4.ms.down"})[1][-3000:], flush=True)
        raise
    ktest(c, "gx.rdna4.ms.down")
    step_kernel(os.path.join(RUN, "serial.log"), START[0])
    print("GREEN", flush=True)


START = [0]


def programs(c):
    sh(c, f"mkdir -p {WORK}/home {WORK}/xdg")
    step_node(c)
    want = fixture_q()
    need(len(want) == 20, "the capture of 5.11. has its 20 queries", len(want))
    step_info(c, want)
    step_libdrm(c, "libdrm-bo", "libdrm-bo.txt")
    step_libdrm(c, "libdrm-cs", "libdrm-cs.txt")
    START[0] = serial_at()
    step_eglinfo(c, want)
    step_gears(c, want)
    kinds([os.path.join(RUN, "trace-eglinfo.txt"), os.path.join(RUN, "trace-gears.txt")])


main()

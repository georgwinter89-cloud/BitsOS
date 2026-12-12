#!/usr/bin/env python3
"""RB-5a/RB-5b scenario driver: Reload over MCP under QEMU with an igb card and <cpus> CPUs, ten times in a row,
then once under memory pressure and once refused for lack of memory.

Usage: reload_scenario.py <mcp host port> <token> <serial log> <bundle dir> <http port as the guest sees it> [cpus]

The bundle dir holds base/KERNEL and base/INITRD (the image's own files). For reload k this script writes
<k>/KERNEL (the same kernel) and <k>/INITRD (the base initramfs with k extra files, so every kernel gets a
different one) and serves them through the shell wrapper's HTTP server. Every step prints one line; exit 0 =
green. Checks per reload, from the serial log (the mirror of RB-4 does not exist yet) unless said otherwise:
  old kernel: kexec reload.jump reload=k devices=<igc...> cpus_stopped=<cpus-1> by_irq=<cpus-1> by_nmi=0
              halted=<cpus-1> init_sent=<cpus-1> init_failed=0
              init_refused=false init_unused_failed=0 bus_master_swept=0 bus_master_refused=0 lint0_extint=true
  new kernel: kexec handover reload=k tsc_from_reload=true initrd_bytes/initrd_fnv of <k>/INITRD,
              time clock.ready source=reload with the first kernel's rate, kernel start reload=k,
              smp done cpus=<cpus> up=<cpus-1> failed=0 (every AP came back from INIT),
              vfs root.ready files=<base + k>; MCP answers again (the time it took is printed: QEMU judges no
              wall-clock bound, CONTRACTS section 4; the Mini-PC's check list has it); then from the new kernel's log
              over MCP (`log`, after its own `kernel start reload=k`): kernel config with this CONFIG,
              time tsc.recheck hypervisor=true outcome=kept|hypervisor over >= 1 s (INT-A1e: log only), no
              tsc.rehandover. These three come late, when init and settingsd write to the console too: a
              program's console output reaches the serial port unlocked and can land inside a kernel line there
              (RB-fl), the log ring holds each record whole."""
import http.client
import json
import os
import re
import shlex
import shutil
import sys
import time

# One wait that ends on progress for every scenario helper (cp/qmp_events.py's): `python3 -I` leaves this folder
# off the path, so its sibling is named here.
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "cp"))
from qmp_events import CEILING_S, QUIET_S, Waiting  # noqa: E402
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
import sudo_console  # noqa: E402  (STB: the first start's answer and sudo, the real path)
import mcp_tls  # noqa: E402

# --selftest checks the MCP log parsing offline against canned answers (15-reload-parser.sh, plain gate).
SELFTEST = sys.argv[1:2] == ["--selftest"]
if not SELFTEST:
    PORT, TOKEN, LOG, BUNDLES, GUEST_HTTP = int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5]
    RB18_PSK = os.environ["RB18_PSK"]
    CPUS = int(sys.argv[6]) if len(sys.argv) > 6 else 1
else:
    LOG = os.devnull
# Every wait ends on progress, not on a budget (W62 KR, nv/41-window-reload: "MCP back within 20 s (20.3 s)" under
# host load): red once the serial log has not grown for QUIET_S (a hung guest), the ceiling only guards against a
# guest that keeps printing forever (both qmp_events.py's, as host/tests/lib-wait.bash).
next_id = 0


def waiting():
    return Waiting(CEILING_S, QUIET_S, LOG)


def need(cond, what, detail=""):
    if not cond:
        tail = ""
        try:
            with open(LOG, "rb") as f:
                tail = f.read()[-3000:].decode("utf-8", "replace")
        except OSError:
            pass
        raise SystemExit(f"RED: {what}\n{detail}\n--- serial tail ---\n{tail}")
    print(f"ok: {what}", flush=True)


def ledger(name):
    """A ktest run over MCP prints no `KTEST ok` line on the serial port: the gate's ledger reads this one."""
    with open(os.path.join(os.path.dirname(LOG), "ledger.txt"), "a") as f:
        f.write(f"KTEST ok {name} (checked by this script)\n")


def connect():
    w = waiting()
    while True:
        try:
            c = mcp_tls.Qemu("127.0.0.1", PORT, timeout=60)
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "rb5a-scenario", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if not w:
                need(False, f"MCP answers on 127.0.0.1:{PORT} before {w.why}", str(e))
            time.sleep(0.5)


def rpc(c, method, params=None):
    global next_id
    next_id += 1
    c.request("POST", "/mcp", json.dumps({"jsonrpc": "2.0", "id": next_id, "method": method, "params": params or {}}),
              {"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"})
    r = c.getresponse()
    data = r.read()
    j = json.loads(data) if data else None
    if r.status != 200 or not j or "result" not in j:
        raise ValueError(f"{method}: HTTP {r.status} {j}")
    return j["result"]


STILL = re.compile(r"Still running: \S+ \(call (\d+)\)")


def texts(r):
    return "\n".join(i.get("text", "") for i in r["content"] if i["type"] == "text")


def call(c, name, args=None):
    """A tool call's (error, text). One past MCP's deadline goes on: its result comes from `output {"call": n}`,
    waited for while the serial log grows (W63 KR, rb/20 in wave 61's gate: the first reload_info outran its
    deadline while settingsd waited for a stick slowed by the host's load, and was red as an answer)."""
    r = rpc(c, "tools/call", {"name": name, "arguments": args or {}})
    err, text = r["isError"], texts(r)
    m = STILL.match(text) if err else None
    if not m:
        return err, text
    n = m.group(1)
    w = waiting()
    while w:
        time.sleep(1)
        r = rpc(c, "tools/call", {"name": "output", "arguments": {"call": int(n)}})
        t = texts(r)
        if re.match(rf"call {n} \S+: finished", t):
            print(f"note: {name} (call {n}) outran MCP's deadline; its result came by output", flush=True)
            return r["isError"], t
    return True, f"{text}\n(still running when the wait ended: {w.why})"


def read_text(c, path):
    """A file's text over MCP (None: not readable, or not there yet)."""
    err, t = call(c, "read_file", {"path": path, "encoding": "text"})
    return None if err else json.loads(t).get("text")


def root_set(c, k, key, value):
    """A system setting is root's (A7; MCP's settings_set without the desk's full access is needs_root): set as
    the settings pages' root helper does, `sudo -S` with the scenarios' password in the console's user shell, after
    the first start's answer if this boot asks it. Typed again only while settingsd's socket is not there yet (no
    answer line); any answer that is not ok is red."""
    screen = lambda: call(c, "screen", {"format": "text"})[1]  # noqa: E731
    type_line = lambda t: call(c, "send_keys", {"text": t + "\n"})  # noqa: E731
    sudo_console.first_start(screen, type_line)
    out = f"/tmp/rb20-set-{k}.json"
    cmd = " ".join(shlex.quote(a) for a in ["sudo", "-k", "-S", "-p", "", "/bin/settingsd", "--socket",
                                              "/run/bitsos/settings.sock", "--json", "--source", "rb20-root", "set", key, value])
    w = waiting()
    while True:
        type_line(f"echo {shlex.quote(sudo_console.PASSWORD)} | {cmd} > {out} 2>&1")
        for _ in range(60):
            time.sleep(0.5)
            got = read_text(c, out) or ""
            answer = next((json.loads(l) for l in got.splitlines() if l.strip().startswith("{") and '"ok"' in l), None)
            if answer is not None:
                need(answer.get("ok") is True, f"before reload {k}: root's settings set {key}={value} (settingsd writes the stick's CONFIG.TXT)", got)
                return
        if not w:
            need(False, f"before reload {k}: root's settings set {key}={value} answered before {w.why}", got)


def serial():
    with open(LOG, "rb") as f:
        return f.read().decode("utf-8", "replace")


# The new kernel's copy check (kexec::boot), one line for the image's read-only part and one for the initramfs:
# `checked` with the size and hash it found, `differs` (red) or `unchecked`.
COPY_CHECKED = (r"kexec reload\.copy_(checked|differs|unchecked) reload=(\d+)(?: what=(\w+))?"
                r"(?: bytes=(\d+) fnv=0x([0-9a-f]+))?")


def read_only_image(read):
    """The image's read-only part as KernelSink stages it (kexec::copycheck::read_only_len bytes from the lowest
    segment's page): each PT_LOAD's file bytes at p_vaddr - lo, zero everywhere else. Built from the KERNEL file
    itself (`read(offset, n)`: its bytes), so the copy check's image hash is compared with a reference outside both
    kernels."""
    head = read(0, 64)
    phoff, phentsize, phnum = int.from_bytes(head[32:40], "little"), int.from_bytes(head[54:56], "little"), int.from_bytes(head[56:58], "little")
    ph = read(phoff, phentsize * phnum)
    segs = []
    for i in range(phnum):
        e = ph[i * phentsize:(i + 1) * phentsize]
        memsz = int.from_bytes(e[40:48], "little")
        if int.from_bytes(e[0:4], "little") == 1 and memsz > 0:  # PT_LOAD, as kexec::elf skips empty ones
            segs.append((int.from_bytes(e[16:24], "little"), memsz, int.from_bytes(e[4:8], "little"),
                         int.from_bytes(e[8:16], "little"), int.from_bytes(e[32:40], "little")))
    lo = min(s[0] for s in segs) & ~0xFFF
    first_w = min([v & ~0xFFF for v, _, fl, _, _ in segs if fl & 2] or [1 << 64])
    ends = [v + m for v, m, fl, _, _ in segs if not fl & 2 and v + m <= first_w]
    out = bytearray(max(ends) - lo if ends else 0)
    for v, _, _, off, filesz in segs:
        at = v - lo
        n = max(0, min(filesz, len(out) - at))
        out[at:at + n] = read(off, n)
    return bytes(out)


_ro_image = {}


def read_only_part(kernel):
    """(length, fnv) of the KERNEL file's read-only image part, read once per file (only the parts it needs: the
    file carries its debug sections too)."""
    if kernel not in _ro_image:
        with open(kernel, "rb") as f:
            def read(off, n):
                f.seek(off)
                return f.read(n)
            b = read_only_image(read)
        _ro_image[kernel] = (len(b), fnv1a64(b))
    return _ro_image[kernel]


def wait_for(pattern, start, what):
    w = waiting()
    rx = re.compile(pattern)
    while True:
        text = serial()[start:]
        # Only whole lines: QEMU may be in the middle of writing the one we look for.
        text = text[:text.rfind("\n") + 1]
        m = rx.search(text)
        if m:
            return m, start + m.end()
        if not w:
            need(False, f"{what} before {w.why}", f"pattern: {pattern}")
        time.sleep(0.2)


LOG_LINE = re.compile(r"#(\d+) \[\s*[\d.]+\] \w (\S+) (\S+) ?(.*)")


def parse_log(t, sub, name):
    """(seq, text) of the records exactly `sub name` in an MCP `log` answer, in answer order. The tool's filters
    are a subsystem with its dotted children and a name prefix, so both are compared exactly here."""
    return [(int(m.group(1)), m.group(4)) for m in map(LOG_LINE.fullmatch, t.splitlines()[1:])
            if m and m.group(2) == sub and m.group(3) == name]


def newest_after(rs, seq):
    """Text of the newest record after `seq`, or None."""
    rs = [r for r in rs if r[0] > seq]
    return rs[-1][1] if rs else None


def config_values(text):
    """The values of a `kernel config` record if they carry the handed-on MCP port and the masked token."""
    m = re.fullmatch(r'values="([^"]*)"', text or "")
    return m.group(1) if m and "mcp_port=8765" in m.group(1) and "token=***" in m.group(1) else None


def logged(c, sub, name):
    """(seq, text) of the newest records `sub name` in the running kernel's log, oldest first (MCP `log`)."""
    err, t = call(c, "log", {"subsystem": sub, "name": name, "max": 50})
    need(not err and t.startswith("log next="), f"MCP log answers for {sub} {name}", t)
    return parse_log(t, sub, name)


def logged_after(c, sub, name, seq, what):
    """The newest `sub name` record after `seq`, waited for while the guest makes progress."""
    w = waiting()
    while True:
        r = newest_after(logged(c, sub, name), seq)
        if r is not None:
            return r
        if not w:
            need(False, f"{what} before {w.why}", f"no {sub} {name} after #{seq}")
        time.sleep(0.5)


def fnv1a64(b):
    h = 0xcbf29ce484222325
    for x in b:
        h = ((h ^ x) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    return h


def newc_entries(data):
    """(name, mode, payload) of every entry before TRAILER!!! in a cpio newc archive."""
    out, off = [], 0
    while off + 110 <= len(data):
        h = data[off:off + 110]
        if h[:6] != b"070701":
            need(False, "the base initramfs is cpio newc", repr(h[:6]))
        mode, size, nlen = int(h[14:22], 16), int(h[54:62], 16), int(h[94:102], 16)
        name = data[off + 110:off + 110 + nlen - 1].decode()
        doff = (off + 110 + nlen + 3) & ~3
        if name == "TRAILER!!!":
            break
        out.append((name, mode, data[doff:doff + size]))
        off = (doff + size + 3) & ~3
    return out


def newc(entries):
    out = bytearray()
    for ino, (name, mode, payload) in enumerate(entries + [("TRAILER!!!", 0, b"")], 1):
        nb = name.encode() + b"\0"
        fields = [ino if name != "TRAILER!!!" else 0, mode, 0, 0, 1, 0, len(payload), 0, 0, 0, 0, len(nb), 0]
        out += b"070701" + b"".join(b"%08X" % f for f in fields) + nb
        out += b"\0" * (-len(out) % 4) + payload
        out += b"\0" * (-len(out) % 4)
    return bytes(out)


def make_bundle(k):
    d = os.path.join(BUNDLES, str(k))
    os.makedirs(d, exist_ok=True)
    dst = os.path.join(d, "KERNEL")
    if not os.path.exists(dst):
        try:
            os.link(os.path.join(BUNDLES, "base", "KERNEL"), dst)
        except OSError:
            shutil.copyfile(os.path.join(BUNDLES, "base", "KERNEL"), dst)
    with open(os.path.join(BUNDLES, "base", "INITRD"), "rb") as f:
        base = newc_entries(f.read())
    extra = [(f"reload-tag-{i}", 0o100644, f"reload {k} file {i}\n".encode()) for i in range(k)]
    data = newc(base + extra)
    with open(os.path.join(d, "INITRD"), "wb") as f:
        f.write(data)
    return len(data), fnv1a64(data)


def reload_once(c, k, base_files, hz0, expect_counter, keys=(), source="unchanged"):
    """One Reload; `keys`: `key=value` the new kernel's CONFIG must hold, `source`: what RB-10's re-read of the
    stick's CONFIG.TXT at the jump logs (`unchanged`, or `stick` after a key was written since the last start)."""
    size, fnv = make_bundle(k)
    start = len(serial())
    t0 = time.time()
    err, t = call(c, "reload", {"url": f"http://10.0.2.2:{GUEST_HTTP}/{k}/", "timeout_ms": 60000})
    need(not err and "reloading once this answer is out" in t and f"Reload counter -> {expect_counter}" in t, f"reload {k}: answered first", t)
    m, pos = wait_for(r"kexec reload\.jump reload=(\d+) devices=(\S*) .*?cpus_stopped=(\d+) by_irq=(\d+) by_nmi=(\d+) "
                      r"stop_us=\d+ halted=(\d+) init_sent=(\d+) init_failed=(\d+)(.*)", start, f"reload {k}: old kernel quiesced and jumped")
    rc = re.search(rf"kexec reload\.config reload={expect_counter} source=(\w+)", serial()[start:pos])
    need(rc and rc.group(1) == source, f"reload {k}: CONFIG.TXT read from the stick again before the jump (source={rc.group(1) if rc else '?'}, want {source})")
    need(int(m.group(1)) == expect_counter and "igc" in m.group(2) and "xhci" in m.group(2),
         f"reload {k}: jump with counter {expect_counter}, igc and xhci quiesced ({m.group(2)})")
    # RB-14: storage was stopped (every disk drained and flushed, usb-msd and xHCI idle) before the jump.
    need(re.search(r"\bstorage_quiet=true\b", m.group(9)) and re.search(r"block shutdown\.done why=\"?reload\"? .*quiet=true", serial()[start:pos]),
         f"reload {k}: storage quiet before the jump (block shutdown.done why=reload quiet=true, storage_quiet=true)")
    o = CPUS - 1
    stopped = tuple(int(m.group(i)) for i in range(3, 9))
    need(stopped == (o, o, 0, o, o, 0), f"reload {k}: {o} APs parked by IPI, halted and sent INIT "
         f"(cpus_stopped/by_irq/by_nmi/halted/init_sent/init_failed = {stopped})")
    rest = m.group(9)
    for want in ("init_refused=false", "init_unused_failed=0", "bus_master_swept=0", "bus_master_refused=0", "lint0_extint=true"):
        need(f" {want} " in rest, f"reload {k}: {want} (INIT from the boot CPU, no function left with bus master, LINT0 back to virtual wire)", rest)
    _, pos = wait_for(r"BitsOS V2 kernel: entry", pos, f"reload {k}: new kernel entered")
    # RB-11: the old kernel hands the fetched KERNEL file's id to the new one in the crash page's marker.
    fk, _ = wait_for(r"kexec reload\.fetched what=kernel .*?fnv=(0x[0-9a-f]+)", start, f"reload {k}: the old kernel logged the kernel id it fetched")
    hk, _ = wait_for(rf"crash kernel_id\.handed kernel_id=(0x[0-9a-f]+) reload={expect_counter}\b", pos, f"reload {k}: the new kernel knows its kernel id")
    need(fk.group(1) == hk.group(1), f"reload {k}: the new kernel's id {hk.group(1)} is the fetched KERNEL file's ({fk.group(1)})")
    m, pos = wait_for(r"time clock\.ready tsc_hz=(\d+) source=(\w+)", pos, f"reload {k}: clock ready")
    need(int(m.group(1)) == hz0 and m.group(2) == "reload", f"reload {k}: TSC rate handed on ({m.group(1)} Hz, source={m.group(2)})")
    m, pos = wait_for(r"kernel start version=\S+ generation=(\d+) reload=(\d+)", pos, f"reload {k}: kernel start line")
    need(int(m.group(2)) == expect_counter, f"reload {k}: kernel start reload={m.group(2)}")
    m, pos = wait_for(r"smp (?:done|not_started) (\S.*)", pos, f"reload {k}: SMP bring-up ran")
    need(CPUS == 1 or (f"cpus={CPUS} " in m.group(1) and f"up={CPUS - 1} failed=0" in m.group(1)),
         f"reload {k}: the new kernel sees all {CPUS} CPUs ({m.group(1)})")
    m, pos = wait_for(r"kexec handover reload=(\d+) tsc_hz=(\d+) tsc_from_reload=(\w+) initrd_bytes=(\d+) initrd_fnv=0x([0-9a-f]+)", pos, f"reload {k}: handover event")
    need(int(m.group(1)) == expect_counter and m.group(3) == "true" and int(m.group(4)) == size and int(m.group(5), 16) == fnv,
         f"reload {k}: the new kernel got bundle {k}'s initramfs ({size} bytes, fnv {fnv:#x})", m.group(0))
    # R-4: the new kernel checked the image's read-only part and the initramfs the stub copied against the hashes
    # the old kernel staged; both are also compared with the host's own reading of the files (a staging bug would
    # give the same wrong hash in both kernels).
    ro, ro_fnv = read_only_part(os.path.join(BUNDLES, "base", "KERNEL"))
    m, at = wait_for(COPY_CHECKED, pos, f"reload {k}: copy check of the image")
    need(m.group(1) == "checked" and int(m.group(2)) == expect_counter and m.group(3) == "image" and int(m.group(4) or -1) == ro
         and int(m.group(5) or "-1", 16) == ro_fnv, f"reload {k}: the copied image is the KERNEL file's ({ro} read-only bytes, fnv {ro_fnv:#x})", m.group(0))
    m, _ = wait_for(COPY_CHECKED, at, f"reload {k}: copy check of the initramfs")
    need(m.group(1) == "checked" and int(m.group(2)) == expect_counter and m.group(3) == "initrd" and int(m.group(4) or -1) == size
         and int(m.group(5) or "-1", 16) == fnv, f"reload {k}: the copied initramfs is the staged one ({size} bytes, fnv {fnv:#x})", m.group(0))
    m, pos = wait_for(r"vfs root\.ready fs=\S+ initramfs_bytes=\d+ files=(\d+)", pos, f"reload {k}: VFS unpacked the initramfs")
    need(int(m.group(1)) == base_files + k, f"reload {k}: VFS has {m.group(1)} initramfs files (base {base_files} + {k})")
    c = connect()
    back = time.time() - t0
    err, t = call(c, "reload_info")
    need(not err and f"reload counter {expect_counter} " in t, f"reload {k}: MCP back after {back:.1f} s, reload_info counter {expect_counter}", t)
    # The time is judged on real hardware only (CONTRACTS section 4; the Mini-PC's check list: within 20 s).
    print(f"time: reload {k}: MCP back after {back:.1f} s", flush=True)
    # The rest from the new kernel's own log over MCP (RB-fl: on serial a program's console output can split
    # these late lines). Anchored at this kernel's start record, so no older record can answer.
    starts = [r for r in logged(c, "kernel", "start") if re.search(rf"\breload={expect_counter}\b", r[1])]
    need(starts, f"reload {k}: MCP log holds this kernel's start (reload={expect_counter})")
    s0 = starts[-1][0]
    t = logged_after(c, "kernel", "config", s0, f"reload {k}: CONFIG read")
    cfg = config_values(t)
    need(cfg, f"reload {k}: CONFIG handed on ({cfg})", t)
    for kv in keys:
        need(kv in cfg.split(), f"reload {k}: the new kernel's CONFIG has {kv}, written to the stick since the last start", cfg)
    # INT-A1e: the handed-on rate is checked against the HPET one second after the calibration; under QEMU that
    # only logs (hypervisor=true), and the rate stays the first kernel's.
    t = logged_after(c, "time", "tsc.recheck", s0, f"reload {k}: handed-on TSC rate re-checked")
    m = re.match(r"outcome=(\w+) handed_hz=(\d+) measured_hz=(\d+) ppm=(-?\d+) span_ms=(\d+) hypervisor=(\w+)", t)
    need(m and m.group(6) == "true" and m.group(1) in ("kept", "hypervisor") and int(m.group(2)) == hz0 and int(m.group(5)) >= 1000,
         f"reload {k}: TSC re-check against the HPET logged only ({m.group(1)}, {m.group(4)} ppm over {m.group(5)} ms)" if m else
         f"reload {k}: TSC re-check line", t)
    need(newest_after(logged(c, "time", "tsc.rehandover"), s0) is None, f"reload {k}: no rate change under QEMU")
    secrets_out_of_the_record(c, f"reload {k}")
    return c, pos


def secrets_out_of_the_record(c, where):
    """RB-18: the token and the (made-up) passphrase were blanked in this kernel's CONFIG record, read from RAM by
    kernel.config.secret, and the passphrase still reached the take-once store (the summary names it)."""
    err, t = call(c, "ktest", {"filter": "kernel.config.secret", "timeout_ms": 60000})
    need(not err and "passed=1" in t, f"{where}: kernel.config.secret green", t)
    err, t = call(c, "reload_info")
    need(not err and "(2 secret values blanked)" in t, f"{where}: two secret values blanked in the record", t)
    starts = logged(c, "kernel", "start")
    v = newest_after(logged(c, "kernel", "config"), starts[-1][0])
    need(v and "wlan_psk=***" in v and "token=***" in v, f"{where}: both secrets arrived from CONFIG.TXT", v)


def free_mb(text):
    return int(re.findall(r"mm frames total_mb=\d+ free_mb=(\d+)", text)[-1])


def main():
    c = connect()
    boot = serial()
    base_files = int(re.search(r"vfs root\.ready fs=\S+ initramfs_bytes=\d+ files=(\d+)", boot).group(1))
    # CP-5: the rate handed on is the HPET calibration's (clock.calibrated), not the first 10 ms PIT rate.
    hz0 = int((re.search(r"time clock\.calibrated tsc_hz=(\d+)", boot) or re.search(r"time clock\.ready tsc_hz=(\d+) source=pit", boot)).group(1))
    free0 = free_mb(boot)
    err, t = call(c, "reload_info")
    need(not err and "reload counter 0 " in t and re.search(r"stub page 0x[0-9a-f]+: ready", t), "first boot: reload_info counter 0, stub page ready", t)
    m = re.search(r"smp (?:done|not_started) (\S.*)", boot)
    need(m and (CPUS == 1 or f"cpus={CPUS} " in m.group(1)), f"first boot: {CPUS} CPUs online", m.group(0) if m else "no smp line")
    print(f"first boot: {base_files} initramfs files, TSC {hz0} Hz, {free0} MiB free, {CPUS} CPUs", flush=True)
    secrets_out_of_the_record(c, "first boot")

    # Refusals over MCP: wrong scheme, not LAN, a dry run that fetches and checks but stays.
    err, t = call(c, "reload", {"url": f"ftp://10.0.2.2:{GUEST_HTTP}/1/"})
    need(err and "wrong URL scheme" in t, "reload refuses ftp://", t)
    err, t = call(c, "reload", {"url": "http://93.184.216.34/KERNEL"})
    need(err and "not on a private network" in t, "reload refuses a public address (R9)", t)
    make_bundle(0)
    err, t = call(c, "reload", {"url": f"http://10.0.2.2:{GUEST_HTTP}/0/", "dry_run": True, "timeout_ms": 60000})
    need(not err and "dry run" in t and "Reload counter -> 1" in t, "dry run fetches and checks, nothing happens", t)
    err, t = call(c, "reload_info")
    need(not err and "reload counter 0 " in t, "still the first kernel after the dry run", t)

    # RB-10: keys written to the stick's CONFIG.TXT between two Reloads (as settingsd does) reach the next kernel
    # and stay for the ones after it; a later line with the same key wins.
    # The file tools never change CONFIG.TXT; settingsd's kernel keys do (kernel.console_font: Restart::Reboot, so
    # settingsd applies nothing now, it only writes the line; kernel.console_log is applied now and written too).
    writes = {2: ("kernel.console_font", "vga"), 6: ("kernel.console_log", "info")}
    times = []
    want = ()
    for k in range(1, 11):
        source = "unchanged"
        if k in writes:
            key, value = writes[k]
            root_set(c, k, key, value)
            err, t = call(c, "read_file", {"path": "/boot/BITSOS2/CONFIG.TXT", "encoding": "text"})
            line = f"{key.split('.', 1)[1]}={value}"
            need(not err and line in t, f"before reload {k}: CONFIG.TXT holds {line}", t)
            make_bundle(k)
            err, t = call(c, "reload", {"url": f"http://10.0.2.2:{GUEST_HTTP}/{k}/", "dry_run": True, "timeout_ms": 60000})
            need(not err and "CONFIG: the stick's CONFIG.TXT (" in t, f"before reload {k}: the dry run names the stick's newer CONFIG.TXT", t)
            want, source = want + (line,), "stick"
        if k == 1:
            # The old kernel's frames go back dirty; the new one must hand none of them out unzeroed (KS, W53).
            err, t = call(c, "ktest", {"filter": "rb.reload.fill_free", "timeout_ms": 60000})
            need(not err and "passed=1" in t, "before reload 1: half the free memory filled with a pattern and freed", t)
            ledger("rb.reload.fill_free")
        t0 = time.time()
        c, _ = reload_once(c, k, base_files, hz0, k, want, source)
        times.append(time.time() - t0)
        if k == 1:
            err, t = call(c, "ktest", {"filter": "rb.reload.zeroed", "timeout_ms": 60000})
            need(not err and "passed=1" in t, "after reload 1: every page a program gets reads zero", t)
            ledger("rb.reload.zeroed")
    err, t = call(c, "reload", {"url": f"http://10.0.2.2:{GUEST_HTTP}/0/", "dry_run": True, "timeout_ms": 60000})
    need(not err and "CONFIG: unchanged since boot (" in t, "dry run after the ten: CONFIG.TXT unchanged since this kernel's start", t)
    print("ten reloads: MCP back after " + " ".join(f"{x:.1f}" for x in times) + " s (QEMU, not judged)", flush=True)

    # Memory pressure: the running kernel keeps only rb_squeeze_mb free, Reload still fits and the new kernel gets
    # the whole memory back.
    err, t = call(c, "ktest", {"filter": "rb.reload.squeeze", "timeout_ms": 60000})
    need(not err and "passed=1" in t, "squeezed the running kernel's free memory", t)
    err, t = call(c, "reload_info")
    m = re.search(r"free for a Reload now: (\d+) MiB", t)
    # 20-reload.sh squeezes to rb_squeeze_mb=$RB_SQUEEZE_MB, 512 (40 until wave 2, 128 until wave 4, 192 until
    # INT-W15, 256 until INT-W27b, 384 until CTX: the test bundle's initramfs grew to ~26 MB, then ~46 MB with WY-1b's
    # foot, ~77 MB with WY-11's Adwaita cursor theme, ~92 MB with SX-3b's bwrap and the whole glibc set, ~145 MB with
    # ctxd and its llama-server; 180.5 MB with the animation sets' boot.png. Since wave 66's repair (R-1) kexec
    # stages it in single frames anywhere in free memory, so it needs no free piece of its size any more).
    squeeze = int(os.environ.get("RB_SQUEEZE_MB", "512"))
    need(m and int(m.group(1)) < squeeze + 8, f"reload_info: only {m.group(1) if m else '?'} MiB to spare", t)
    c, pos = reload_once(c, 11, base_files, hz0, 11)
    after = free_mb(serial()[serial().rfind("BitsOS V2 kernel: entry"):])
    need(abs(after - free0) <= 16, f"under pressure: the new kernel has {after} MiB free again (first boot {free0})")

    # Too little memory: refused, the running kernel goes on.
    err, t = call(c, "ktest", {"filter": "rb.reload.choke", "timeout_ms": 60000})
    need(not err and "passed=1" in t, "choked the running kernel's free memory", t)
    make_bundle(12)
    start = len(serial())
    err, t = call(c, "reload", {"url": f"http://10.0.2.2:{GUEST_HTTP}/12/", "timeout_ms": 60000})
    need(err and "does not fit" in t, "reload refused: does not fit", t)
    wait_for(r"kexec reload\.refused", start, "refusal logged")
    err, t = call(c, "reload_info")
    need(not err and "reload counter 11 " in t, "the running kernel goes on after the refusal", t)
    err, t = call(c, "version")
    need(not err and "BitsOS V2" in t, "MCP still answers", t)
    need(TOKEN not in serial(), "the token never appears in the log (R8i)")
    need(RB18_PSK not in serial(), "the passphrase never appears in the log (RB-18)")
    print(f"rb reload: green (refusals, dry run, 10 reloads (settingsd's CONFIG.TXT keys written before 2 and 6 handed on) with igb + xhci and {CPUS} CPUs, one under memory pressure, one refused for memory)")


def selftest():
    """The parsing of the late checks against canned `log` answers in the format of klogd::tool::render."""
    t = "\n".join([
        "log next=31 oldest=2 shown=6 missed=3",
        "#4 [    0.010000] I kernel start version=0.1 generation=7 reload=0",
        "[... 3 records lost]",
        '#9 [    0.120000] I kernel config values="loglevel=info mcp_port=8765 panic=halt token=***"',
        "#12 [    0.900000] I kernel.boot config.extra values=x",
        "#20 [    2.000000] I kernel start version=0.1 generation=7 reload=1",
        '#21 [    2.100000] I kernel config values="loglevel=info mcp_port=8765 panic=halt rb_choke_mb=10 token=***"',
        "#22 [    2.200000] I kernel configs.other n=1",
        "#30 [    3.000000] I kernel config",
    ])
    need(parse_log(t, "kernel", "start") == [(4, "version=0.1 generation=7 reload=0"), (20, "version=0.1 generation=7 reload=1")],
         "parse_log: both start records, gap line skipped")
    cfgs = parse_log(t, "kernel", "config")
    need([r[0] for r in cfgs] == [9, 21, 30], "parse_log: exact subsystem and name (no kernel.boot, no configs.other)", repr(cfgs))
    need(cfgs[-1] == (30, ""), "parse_log: a record without fields has empty text", repr(cfgs[-1]))
    need(newest_after(cfgs[:2], 20) == cfgs[1][1], "newest_after: only a record after this kernel's start answers")
    need(newest_after(cfgs[:1], 20) is None, "newest_after: an older kernel's config does not answer")
    need(config_values(cfgs[1][1]) == "loglevel=info mcp_port=8765 panic=halt rb_choke_mb=10 token=***", "config_values: accepts the handed-on config")
    for bad in ("", 'values="loglevel=info panic=halt token=***"', 'values="mcp_port=8765 token=rb5a-scenario-token-91c2"',
                'values="mcp_port=8765 tok init: Bit en=***', 'values="mcp_port=8765 token=***" extra=1', None):
        need(config_values(bad) is None, f"config_values: rejects {bad!r}")
    need(parse_log("log next=0 oldest=0 shown=0 missed=0", "kernel", "config") == [], "parse_log: an empty answer has no records")
    ok = re.search(COPY_CHECKED, "I kexec reload.copy_checked reload=3 what=initrd bytes=180453376 fnv=0x1f2e3d4c5b6a7988")
    need(ok and ok.groups() == ("checked", "3", "initrd", "180453376", "1f2e3d4c5b6a7988"), "COPY_CHECKED: reads the check's line", repr(ok and ok.groups()))
    bad = re.search(COPY_CHECKED, "E kexec reload.copy_differs reload=3 what=image want_bytes=1 want_fnv=0x1 got_bytes=1 got_fnv=0x2")
    need(bad and bad.group(1) == "differs" and bad.group(3) == "image" and bad.group(4) is None,
         "COPY_CHECKED: a difference is found, never read as checked", repr(bad and bad.groups()))
    none = re.search(COPY_CHECKED, "W kexec reload.copy_unchecked reload=3 \"the kernel before handed on no hashes\"")
    need(none and none.group(1) == "unchecked" and none.group(3) is None, "COPY_CHECKED: a Reload without a note", repr(none and none.groups()))
    image_part_is_built_like_kernelsink()
    waits_end_on_progress()
    late_calls_are_followed()
    print("rb reload parser: green")


def image_part_is_built_like_kernelsink():
    """read_only_image on a hand-built ELF: text (file bytes shorter than memory) and rodata one page apart, an empty
    segment ignored, data (PF_W) left out; gaps zero."""
    def phdr(flags, off, vaddr, filesz, memsz):
        return ((1).to_bytes(4, "little") + flags.to_bytes(4, "little") + off.to_bytes(8, "little") + vaddr.to_bytes(8, "little")
                + vaddr.to_bytes(8, "little") + filesz.to_bytes(8, "little") + memsz.to_bytes(8, "little") + (0x1000).to_bytes(8, "little"))
    base = 0xFFFFFFFF80000000
    phs = [phdr(5, 0x1000, base + 0x10, 3, 8), phdr(4, 0x2000, base + 0x1000, 4, 4), phdr(4, 0x3000, base + 0x5000, 0, 0),
           phdr(6, 0x3000, base + 0x2000, 2, 0x100)]
    head = bytearray(64)
    head[32:40] = (64).to_bytes(8, "little")
    head[54:56] = (56).to_bytes(2, "little")
    head[56:58] = len(phs).to_bytes(2, "little")
    elf = bytearray(bytes(head) + b"".join(phs))
    elf += bytes(0x3100 - len(elf))
    elf[0x1000:0x1003], elf[0x2000:0x2004], elf[0x3000:0x3002] = b"TXT", b"RODA", b"WD"
    want = bytes(0x10) + b"TXT" + bytes(0x1000 - 0x13) + b"RODA"
    got = read_only_image(lambda off, n: bytes(elf[off:off + n]))
    need(got == want, "read_only_image: text and rodata at their places, data and the empty segment left out", repr(got[:0x20]))


def waits_end_on_progress():
    """wait_for finds a whole line in the log and goes on while the log grows; a silent log ends it red, with why."""
    global LOG, QUIET_S
    import tempfile
    import threading
    old = (LOG, QUIET_S)
    with tempfile.TemporaryDirectory() as d:
        LOG, QUIET_S = os.path.join(d, "serial.log"), 1
        with open(LOG, "w") as f:
            f.write("I kernel start reload=1\nI vfs root.ready fs=x initramfs_bytes=1 files=3\nI half a li")
        m, _ = wait_for(r"root\.ready .* files=(\d+)", 0, "a line already in the log")
        need(m.group(1) == "3", "wait_for: the line already in the log answers")

        def grow():
            for i in range(4):
                time.sleep(0.5)
                with open(LOG, "a") as f:
                    f.write(f"ne {i}\n" if i < 3 else "I mcp listen.ready port=8765\n")
        t = threading.Thread(target=grow)
        t0 = time.time()
        t.start()
        wait_for(r"mcp listen\.ready", 0, "a line that comes after 2 s of a growing log (quiet bound 1 s)")
        t.join()
        need(time.time() - t0 >= 1.9, "wait_for: a log that grows is waited for past the quiet bound")
        try:
            wait_for(r"never written", 0, "a line that never comes")
            need(False, "wait_for: a silent log ends the wait")
        except SystemExit as e:
            need("before no new serial output for 1 s" in str(e), "wait_for: a silent log ends it red and says why", str(e)[:200])
    LOG, QUIET_S = old


def late_calls_are_followed():
    """A call past MCP's deadline is asked for by `output` until it finished; its result is the call's answer."""
    global rpc
    real = rpc
    asked = []
    answers = [
        (True, "Still running: reload_info (call 4) did not return before its deadline passed. output {\"call\":4} shows ..."),
        (False, "call 4 reload_info: running after 6.0 s (deadline passed 1.0 s ago)"),
        (False, "call 4 reload_info: finished after 7.5 s\nreload counter 0 (first kernel)"),
    ]

    def fake(c, method, params=None):
        asked.append(params)
        err, t = answers[len(asked) - 1]
        return {"isError": err, "content": [{"type": "text", "text": t}]}
    rpc = fake
    try:
        err, t = call(None, "reload_info")
    finally:
        rpc = real
    need(not err and "reload counter 0 " in t, "call: a call past its deadline answers with its result from output", t)
    need([p["name"] for p in asked] == ["reload_info", "output", "output"] and asked[1]["arguments"] == {"call": 4}, "call: output is asked with the call's number", asked)


selftest() if SELFTEST else main()

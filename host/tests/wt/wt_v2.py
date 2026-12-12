#!/usr/bin/env python3
"""WT (step 57a): winetest on V2 in QEMU through MCP, driven by v2.sh. Waits for the data volume, fetches winetest,
the item list and wt-loop.sh from v2.sh's HTTP server (10.0.2.2, QEMU's user network) with BusyBox's wget and
checks their sha256, makes the work folder and the Windows folder with root's first start of the launcher (as the
ktest ul.wine.console does; MCP's run is uid 1000, so root's part is typed at the console shell over QMP), then starts wt-loop.sh as uid 1000 (build rule 11: Wine's own user) on its own session, so a lost MCP
connection does not end it, and follows its log. The loop ends silent items itself (QUIET seconds); this script
stops only when nothing on V2 grew for twice that (the loop's own end did not come), or when the loop says done.
Then the work folder comes back as a tar (read_file) and is unpacked under the run folder.

Usage: wt_v2.py <mcp port> <token> <qmp socket> <run dir> <http port> <tag> <quiet s>
(the first four as host/tests/dr/mcp_client.py reads them; the serial log is <run dir>/serial.log)."""
import hashlib
import os
import re
import subprocess
import sys
import tarfile
import time

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../dr"))
import mcp_client as m  # noqa: E402
from mcp_client import call, need  # noqa: E402

QMP, HTTP, TAG, QUIET = sys.argv[3], int(sys.argv[5]), sys.argv[6], int(sys.argv[7])
SRV = os.path.join(m.RUN, "srv")
SERIAL = os.path.join(m.RUN, "serial.log")
QMP_TYPE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../mcp/qmp_type.py")
D = "/data/wt"
T = "/tmp/wt"
WINE = "/boot/BITSOS2/bin/wine"
TREE = "/boot/BITSOS2/wine"
ENV = {"PATH": "/bin:/sbin:/usr/bin:/boot/BITSOS2/bin", "HOME": "/", "LANG": "en_US.UTF-8"}
POLL = 10


def sh(c, script, timeout_ms=60000):
    """(exit code or None, its stdout, the whole answer) of /bin/sh -c SCRIPT over MCP."""
    err, text, _ = call(c, "run", {"path": "/bin/sh", "args": ["-c", script], "env": ENV, "timeout_ms": timeout_ms, "kill_after_ms": timeout_ms})
    st = re.search(r"ended: exit (\d+)", text)
    out = re.search(r"\n--- stdout \(\d+ bytes\) ---\n(.*?)\n?--- stderr \(", text, re.S)
    return (int(st[1]) if st and not err else None), (out[1] if out else ""), text


def sha(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def typed(text):
    """Types TEXT into V2's root console shell (QMP keys, host/tests/mcp/qmp_type.py)."""
    r = subprocess.run([sys.executable, "-I", QMP_TYPE, QMP, text], capture_output=True, text=True)
    need(r.returncode == 0, f"typed {text!r} at the console", r.stdout + r.stderr)


def wait_serial(pattern, what):
    """Until the serial log has a line matching PATTERN; red when the log stops growing for QUIET seconds."""
    rx, size, since = re.compile(pattern, re.M), -1, time.time()
    while True:
        text = open(SERIAL, "rb").read().decode("utf-8", "replace") if os.path.exists(SERIAL) else ""
        if rx.search(text):
            return
        if len(text) != size:
            size, since = len(text), time.time()
        if time.time() - since > QUIET:
            need(False, f"{what} (the serial log stood still for {QUIET} s)", text[-2000:])
        time.sleep(1)


def main():
    c = m.connect(600)
    rc, out, t = sh(c, "id -u")
    need(rc == 0 and out.strip() == "1000", "MCP's run is uid 1000 (Wine's own user)", t)
    # The kernel mounts /data after boot: wait while its state says it is still coming.
    rc, out, t = sh(c, "while case $(head -n 1 /run/bitsos/data-state 2>/dev/null) in waiting* | creating* | '') true ;; *) false ;; esac; "
                       "do sleep 1; done; head -n 1 /run/bitsos/data-state", 900000)
    need(rc == 0 and out.startswith("mounted ") and " rw" in out, "the data volume is mounted rw", t)
    kill = f"env WINEPREFIX=/data/windows LD_LIBRARY_PATH={TREE}/lib {TREE}/bin/wineserver -k"
    with open(os.path.join(SRV, "start.sh"), "w") as f:
        f.write(f"""#!/bin/sh
# Written by wt_v2.py: wt-loop.sh as Wine's user, its exit code into loop.rc.
cd {D} || exit 1
export HOME=/data/home/1000 XDG_RUNTIME_DIR=/run/user/1000 LANG=en_US.UTF-8 PATH={ENV['PATH']}
export WT_WINE="sh {WINE}" WT_KILL="{kill}"
sh {D}/wt-loop.sh {D}/work {D}/winetest.exe {TAG} {QUIET} >>{D}/loop.log 2>&1
echo $? >{D}/loop.rc
""")
    # Only root may make a folder in /data and start the launcher's first run, which makes uid 1000's Windows folder
    # (as the ktest ul.wine.console does); MCP's run is uid 1000, so root's part is typed at the console shell.
    with open(os.path.join(SRV, "root"), "w") as f:
        f.write(f"""#!/bin/sh
# Written by wt_v2.py, typed at V2's root console: the work folder, then the launcher's first start.
mkdir -p {D}/work && cp {T}/winetest.exe {T}/list.txt {T}/wt-loop.sh {T}/start.sh {D}/ && cp -n {D}/list.txt {D}/work/list.txt &&
  rm -f {D}/loop.rc && chown -R 1000:1000 {D} || {{ echo failed >{T}/root.rc; exit 1; }}
sh {WINE} --console cmd /c ver >{T}/first.txt 2>&1
echo $? >{T}/root.rc
""")
    files = {f: sha(os.path.join(SRV, f)) for f in ("winetest.exe", "list.txt", "wt-loop.sh", "start.sh", "root")}
    got = " && ".join(f"wget -q -O {T}/{f} http://10.0.2.2:{HTTP}/{f}" for f in files)
    rc, _, t = sh(c, f"rm -rf {T} && mkdir -p {T} && {got} && sha256sum {' '.join(f'{T}/{f}' for f in files)}", 900000)
    need(rc == 0 and all(f"{h}  {T}/{f}" in t for f, h in files.items()), "winetest, the list and the loop came over whole (sha256)", t)
    wait_serial(r"init: (started the console shell|first start: asking)", "the console shell")
    # STB: the first start's answer, then root's console shell through Alt+Up and sudo (as before wave 64).
    r = subprocess.run([sys.executable, "-I", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib", "sudo_console.py"), QMP, SERIAL, "root"], capture_output=True, text=True)
    need(r.returncode == 0, "root's console shell through sudo", r.stdout + r.stderr)
    typed(f"sh {T}/root\n")
    size, since = -1, time.time()
    while True:
        rc, out, t = sh(c, f"cat {T}/root.rc 2>/dev/null; ls -l {T} /data/windows 2>/dev/null | wc -c")
        done, grew = (out.splitlines() + ["", ""])[:2] if len(out.splitlines()) > 1 else ("", out.strip())
        if done.strip():
            break
        if grew != size:
            size, since = grew, time.time()
        if time.time() - since > QUIET:
            need(False, f"root's part made no progress for {QUIET} s", t)
        time.sleep(2)
    _, first, _ = sh(c, f"cat {T}/first.txt")
    need(done.strip() == "0" and "Microsoft Windows" in first, "root's first start of the launcher made the Windows folder (cmd /c ver)", first)
    rc, out, t = sh(c, "cat /proc/bitsos/syscalls")
    need(rc == 0 and "usercopy " in out, "uid 1000 reads /proc/bitsos/syscalls (the loop's snapshots)", t)
    rc, _, t = sh(c, f"setsid sh {D}/start.sh </dev/null >/dev/null 2>&1 & echo started")
    need(rc == 0 and "started" in t, "wt-loop.sh runs as uid 1000 on its own session", t)
    probe = (f"cat {D}/loop.log 2>/dev/null | wc -c; d=$(ls -td {D}/work/items/* 2>/dev/null | head -n 1); "
             f"cat \"$d/report.txt\" \"$d/out.txt\" 2>/dev/null | wc -c; cat {D}/loop.rc 2>/dev/null || echo running; "
             f"tail -n 1 {D}/loop.log 2>/dev/null")
    last, since, said = None, time.time(), ""
    while True:
        time.sleep(POLL)
        try:
            rc, out, t = sh(c, probe)
        except (OSError, ValueError) as e:
            print(f"wt: MCP: {e}; connecting again", flush=True)
            c = m.connect(2 * QUIET)
            continue
        out = out.splitlines()
        now, state, tail = out[:2], (out[2] if len(out) > 2 else ""), (out[3] if len(out) > 3 else "")
        if tail != said:
            print(tail, flush=True)
            said = tail
        if state != "running":
            break
        if now != last:
            last, since = now, time.time()
        elif time.time() - since > 2 * QUIET:
            need(False, f"V2 made no progress for {2 * QUIET} s (the loop's own end at {QUIET} s did not come)", t)
    need(state == "0" and said.startswith("wt: done"), f"wt-loop.sh ended 0 with its done line (loop.rc {state})", said)
    rc, _, t = sh(c, f"tar -cf {D}/work.tar -C {D} work loop.log && ls -l {D}/work.tar", 600000)
    need(rc == 0, "the work folder as a tar", t)
    tar = os.path.join(m.RUN, "v2-work.tar")
    with open(tar, "wb") as f:
        bad = m.read_file_all(c, f"{D}/work.tar", f)
    need(bad is None, f"the work folder came back ({D}/work.tar)", bad or "")
    with tarfile.open(tar) as tf:
        tf.extractall(os.path.join(m.RUN, "v2"), filter="data")
    print(f"wt: V2's work folder: {os.path.join(m.RUN, 'v2', 'work')}")


if __name__ == "__main__":
    main()

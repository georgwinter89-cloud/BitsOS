#!/usr/bin/env python3
"""RV-6 on V2 through MCP (QEMU hostfwd) and the root console shell (QMP keys through mcp/qmp_type.py): root installs
jq from the fixture mirror while a uid 1000 spy tries to reach the hooks' output folders by their paths.
Usage: pk_hookfd_check.py <host port> <token> <qmp socket> <serial log> <http port>. Exit 0 = green."""
import base64
import http.client
import json
import os
import re
import subprocess
import sys
import time
sys.path.insert(0, __import__("os").path.join(__import__("os").path.dirname(__import__("os").path.abspath(__file__)), "..", "lib"))
import mcp_tls  # noqa: E402

sys.dont_write_bytecode = True
PORT, TOKEN, QMP_PATH, LOG, HTTP = int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5])
BP, BR, BB = "/bin/bitspkg", "/bin/bitsrun", "/bin/busybox"
W = "/tmp/pkhook"
R = W + "/root"
M = f"http://10.0.2.2:{HTTP}"
QMP_TYPE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "mcp", "qmp_type.py")
next_id = 0


def need(cond, what, detail=""):
    if not cond:
        raise SystemExit(f"RED: {what}\n{str(detail)[:4000]}")
    print(f"ok   {what}", flush=True)


def rpc(c, method, params=None):
    global next_id
    next_id += 1
    c.request("POST", "/mcp", json.dumps({"jsonrpc": "2.0", "id": next_id, "method": method, "params": params or {}}),
              {"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"})
    r = c.getresponse()
    j = json.loads(r.read() or b"null")
    if r.status != 200 or not j or "result" not in j:
        raise ValueError(f"{method}: HTTP {r.status} {j}")
    return j["result"]


def connect(wait_s):
    end = time.time() + wait_s
    while True:
        try:
            c = mcp_tls.Qemu("127.0.0.1", PORT, timeout=120)
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "pk-hookfd", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if time.time() > end:
                raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{PORT}: {e}")
            time.sleep(1)


def call(c, name, args=None):
    r = rpc(c, "tools/call", {"name": name, "arguments": args or {}})
    return r["isError"], "\n".join(i.get("text", "") for i in r["content"] if i["type"] == "text")


def read(c, path):
    err, t = call(c, "read_file", {"path": path})
    if err:
        return None
    try:
        j = json.loads(t)
        return j["text"] if "text" in j else base64.b64decode(j.get("data", "")).decode("utf-8", "replace")
    except (ValueError, KeyError, TypeError):
        return t


def put(c, path, data):
    step = 96 * 1024
    for off in range(0, max(len(data), 1), step):
        err, t = call(c, "write_file", {"path": path, "data": base64.b64encode(data[off:off + step]).decode(), "offset": off})
        if err:
            raise SystemExit(f"RED: write_file {path}: {t}")


def run(c, argv, timeout_ms=60000):
    err, t = call(c, "run", {"path": argv[0], "args": argv[1:], "timeout_ms": timeout_ms, "kill_after_ms": timeout_ms})
    if err or "\n--- stdout (" not in t:
        return None, t, t
    head, rest = t.split("\n--- stdout (", 1)
    out, errpart = rest.split("\n--- stderr (", 1)
    body = lambda part: part.split(") ---", 1)[1].removeprefix("\n")
    return head.splitlines()[0], body(out), body(errpart)


def ok(st):
    return bool(st) and st.endswith("exit 0")


def serial():
    with open(LOG, "rb") as f:
        return f.read().decode("utf-8", "replace")


def wait_serial(pattern, what, timeout=60):
    end = time.time() + timeout
    rx = re.compile(pattern, re.M)
    while time.time() < end:
        if rx.search(serial()):
            return
        time.sleep(0.5)
    raise SystemExit(f"RED: {what}: no /{pattern}/ in the serial log\n" + "\n".join(serial().splitlines()[-30:]))


SOURCES = f'[[source]]\nname = "fixture"\nservers = ["{M}/main/$repo"]\nsig_db = "optional"\nkeyring = "archlinux"\n'

# The spy, a plain uid 1000 process: every round it looks for a hooks' work folder and tries what a program of the
# desktop's uid could try by path. Each line of its log is one thing it saw or reached (each said once).
SPY = f"""#!/bin/sh
BB={BB}
L={W}/spy
$BB id > $L/id.txt
said() {{ $BB grep -qxF "$1" $L/log || echo "$1" >> $L/log; }}
: > $L/log
echo ready > $L/ready
n=0
until=$(( $($BB date +%s) + 900 ))
while [ ! -e {W}/stop ] && [ "$($BB date +%s)" -lt $until ]; do
    n=$((n + 1))
    for t in {R}/apps/*/.new-*/.trig; do
        [ -d "$t" ] || {{ $BB usleep 20000; continue; }}
        said "seen $t"
        $BB ls "$t" > /dev/null 2>&1 && said "reached list $t"
        for k in 1 2 3 4 5 6 7 8; do
            $BB ls "$t/out-$k" > /dev/null 2>&1 && said "reached list $t/out-$k"
            $BB ln -s /etc "$t/out-$k/planted" 2> /dev/null && said "reached plant $t/out-$k"
            $BB cat "$t/stdout-$k" > /dev/null 2>&1 && said "reached read $t/stdout-$k"
        done
        for p in /proc/[0-9]*; do
            for d in 0 3; do
                f=$($BB readlink "$p/fd/$d" 2> /dev/null) || continue
                case "$f" in
                    *.trig/out-*) said "proc-fd $p/fd/$d $f"; $BB ls "$p/fd/$d/" > /dev/null 2>&1 && said "proc-open $p/fd/$d $f";;
                esac
            done
        done
    done
done
echo "end $n" >> $L/end
"""

# Root's part, typed into the console shell: the spy started as uid 1000, then the install.
GO = f"""#!/bin/sh
B={BP}
BB={BB}
o() {{ n=$1; shift; "$@" > {W}/out/$n.txt 2>&1; echo "exit $?" >> {W}/out/$n.txt; }}
mkdir -p {W}/out {W}/spy {R}/etc/bitspkg/keyrings
cp {W}/keyrings/* {R}/etc/bitspkg/keyrings/
o refresh $B --root {R} --settings none refresh --sources {W}/src.toml
$BB chown 1000:1000 {W}/spy
$BB chpst -u user:user $BB sh {W}/spy.sh &
while [ ! -e {W}/spy/ready ]; do $BB sleep 1; done
o jq $B --root {R} --settings none install jq --sources {W}/src.toml
o verify $B --root {R} --settings none verify --store
touch {W}/stop
wait
id > {W}/out/id.txt
chmod -R a+rX {W}/out
echo done > {W}/out/done
"""


def main():
    c = connect(300)
    st, out, err = run(c, [BB, "mkdir", "-p", W + "/keyrings"])
    need(ok(st), "scratch folder", f"{st}{out}{err}")
    for f in sorted(os.listdir("/usr/share/pacman/keyrings")):
        put(c, f"{W}/keyrings/{f}", open(f"/usr/share/pacman/keyrings/{f}", "rb").read())
    put(c, W + "/src.toml", SOURCES.encode())
    put(c, W + "/go", GO.encode())
    put(c, W + "/spy.sh", SPY.encode())

    wait_serial(r"init: (started the console shell|first start: asking)", "the console shell", 120)
    # STB: the console starts as the user; the first start's answer, then root's shell through Alt+Up and sudo.
    sudo = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib", "sudo_console.py")
    root = subprocess.run([sys.executable, "-I", sudo, QMP_PATH, LOG, "root"], capture_output=True, text=True)
    need(root.returncode == 0, "root's console shell through sudo", root.stdout + root.stderr)
    subprocess.run([sys.executable, "-I", QMP_TYPE, QMP_PATH, "\\n"], check=True)
    subprocess.run([sys.executable, "-I", QMP_TYPE, QMP_PATH, f"sh {W}/go\\n"], check=True)
    end = time.time() + 900
    while time.time() < end and read(c, f"{W}/out/done") is None:
        time.sleep(3)
    need(read(c, f"{W}/out/done") is not None, "the root run finished", "\n".join(serial().splitlines()[-40:]))
    o = {n: read(c, f"{W}/out/{n}.txt") or "" for n in ["refresh", "jq", "verify", "id"]}
    need("uid=0" in o["id"], "the install was root's", o["id"])
    need(o["refresh"].rstrip().endswith("exit 0"), "refresh from the fixture mirror", o["refresh"])

    spy_id = read(c, f"{W}/spy/id.txt") or ""
    need("uid=1000" in spy_id, "the spy ran as uid 1000", spy_id)
    need((read(c, f"{W}/spy/end") or "").startswith("end "), "the spy ended when the install was done", read(c, f"{W}/spy/end"))
    log = (read(c, f"{W}/spy/log") or "").splitlines()
    need(any(l.startswith("seen ") for l in log), "the spy saw the hooks' work folder while they ran (the check is not empty)", "\n".join(log))
    reached = [l for l in log if l.startswith("reached ")]
    need(not reached, "uid 1000 reached nothing of the hooks' folders by path (no listing, no link planted, no stdout read)", "\n".join(reached))
    proc = [l for l in log if l.startswith("proc-")]
    # Linux's own rule, not a gap of V2: the same uid may open the hook's descriptors through /proc under every
    # Yama scope (PTRACE_MODE_READ_FSCREDS); only another uid for the hooks would close it, which RV-6 ruled out.
    print(f"note {len(proc)} line(s) of what uid 1000 opened through /proc (the same uid's right on Linux, not judged)")
    for l in proc[:10]:
        print(f"note {l}")

    jq = o["jq"]
    need(jq.rstrip().endswith("exit 0") and "Installiert: jq 1.8.2-1.1+1" in jq, "jq installed as root", jq)
    need("Hook 11-glibc-ldconfig: emuliert (ldconfig): root/etc/ld.so.cache" in jq and "Hook 10-glibc-locale-gen: emuliert (localedef)" in jq,
         "the hooks (uid 1000) made their outputs through the folder root handed over", jq)
    need(o["verify"].startswith("verify: all good (1 packages, 1 versions"), "verify --store clean: the outputs in the tree are what the manifest hashed", o["verify"])
    cache = f"{R}/apps/jq/current/root/etc/ld.so.cache"
    st, out, err = run(c, [BB, "stat", "-c", "%u %h %s", cache])
    need(ok(st) and out.split()[0] == "0" and int(out.split()[2]) > 0, "ld.so.cache in the tree is root's store file", f"{st}\n{out}{err}")
    st, out, err = run(c, [BB, "find", f"{R}/apps", "-name", "planted"])
    need(ok(st) and not out.strip(), "nothing the spy tried to plant is in the store or the tree", f"{st}\n{out}{err}")
    st, out, err = run(c, [BR, "--store", R, "jq", "-n", "[1+1]"])
    need(ok(st) and "2" in out, "jq runs through bitsrun as uid 1000 (its ld.so.cache from the hook)", f"{st}\n{out}{err}")


main()

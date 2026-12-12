#!/bin/bash
# RV-8 on V2 (QEMU): ctxd's extract worker puts itself under its seccomp filter (static musl; the allow list was
# found with glibc on CachyOS) and still extracts: a PDF, a DOCX and a text file from the stick, and a missing file is
# its own error, and the kernel logged that this worker (by its pid) attached a seccomp filter. The filter's refusals
# themselves are proven on CachyOS's kernel (user/services/ctxd/tests/extract_filter.rs, and extract_files.rs that
# the real worker runs under it) and V2's seccomp by its ktests.
# proves: ctxd's extract worker attaches its seccomp filter on V2 and under it extracts a PDF, a DOCX and a text file as uid 1000
# run: fullrun
# vcpus: 2
# mem: 2G
set -eu
export LC_ALL=C
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/cx-22-worker-filter-v2}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
LO="${BITSOS_PORT_LO:-29500}"
FWD=$((LO + 62))
TOKEN="rv8-worker-filter-7a1e"
LOG="$RUN_DIR/serial.log"
NAME=cx-worker
IMG="target/xtask/$NAME.img"

QPID=""
stop() {
    [ -n "$QPID" ] && kill "$QPID" 2>/dev/null || true
    pf="target/xtask/qemu-$NAME.pid"
    if [ -f "$pf" ]; then
        pid="$(head -1 "$pf")"
        if tr '\0' ' ' < "/proc/$pid/cmdline" 2>/dev/null | grep -Eq -- "-name v2-[A-Za-z0-9]+-$NAME( |$)"; then kill "$pid" 2>/dev/null || true; fi
    fi
    [ -n "$QPID" ] && wait "$QPID" 2>/dev/null || true
}
trap stop EXIT

mcp_image --name "$NAME" --config-extra "token=$TOKEN;mcp_port=8765;loglevel=info;nvme_write=off"
[ -f "$IMG" ] || { echo "RED: no image $IMG"; exit 1; }
mmd -i "$IMG" ::BITSOS2/CXTEST
printf 'Lieber Georg, die Rechnung liegt bei.\n' > "$RUN_DIR/brief.txt"
mcopy -i "$IMG" host/tests/cx/fixtures/lohnsteuer.pdf host/tests/cx/fixtures/gartenplan.docx "$RUN_DIR/brief.txt" ::BITSOS2/CXTEST/

rm -f "$LOG"
cargo xtask qemu --name "$NAME" --net virtio --hostfwd "$FWD:8765" --timeout 600 --serial-log "$LOG" > "$RUN_DIR/qemu.out" 2>&1 &
QPID=$!
python3 -I - "$FWD" "$TOKEN" "$RUN_DIR" <<'PY'
import http.client, json, re, sys, time
sys.path.insert(0, "host/tests/lib")  # the scenario runs from the repository
import mcp_tls
PORT, TOKEN, RUN_DIR = int(sys.argv[1]), sys.argv[2], sys.argv[3]
n = 0
def rpc(c, method, params):
    global n
    n += 1
    c.request("POST", "/mcp", json.dumps({"jsonrpc": "2.0", "id": n, "method": method, "params": params}), {"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"})
    r = c.getresponse()
    data = r.read()
    if r.status != 200:
        raise ValueError(f"{method}: HTTP {r.status} {data[:200]}")
    return json.loads(data)
end = time.time() + 300
while True:
    try:
        c = mcp_tls.Qemu("127.0.0.1", PORT, timeout=300)
        rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "rv8", "version": "1"}})
        break
    except (OSError, http.client.HTTPException, ValueError) as e:
        if time.time() > end:
            raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{PORT}: {e}")
        time.sleep(1)
files = ["/boot/BITSOS2/CXTEST/lohnsteuer.pdf", "/boot/BITSOS2/CXTEST/gartenplan.docx", "/boot/BITSOS2/CXTEST/brief.txt", "/nonexistent"]
stdin = "".join(json.dumps({"path": f, "max_text_bytes": 100000}) + "\n" for f in files)
j = rpc(c, "tools/call", {"name": "run", "arguments": {"path": "/bin/ctxd", "args": ["extract-worker", "1024", "20"], "stdin": stdin, "timeout_ms": 120000}})
text = "\n".join(i.get("text", "") for i in j.get("result", {}).get("content", []) if i.get("type") == "text")
m = re.match(r"pid (\d+) ended: exit (\d+)\n--- stdout \(\d+ bytes\) ---\n(.*)\n?--- stderr \(\d+ bytes\) ---\n(.*)", text, re.S)
if not m:
    raise SystemExit(f"RED: run ctxd extract-worker: {text[:1500]}")
code, out = int(m.group(2)), m.group(3)
open(f"{RUN_DIR}/worker.pid", "w").write(m.group(1))
answers = [json.loads(l) for l in out.splitlines() if l.strip()]
def need(cond, what):
    if not cond:
        raise SystemExit(f"RED: {what}\nexit {code}\n{out[:3000]}")
    print(f"ok   {what}")
need(code == 0 and len(answers) == 4, "the worker answered all four requests and ended normally")
need(all(not (a.get("err") or "").startswith("no_limits") for a in answers), "it set its limits and its filter")
need(answers[0]["ok"] and "Lohnsteuer" in answers[0]["ok"]["text"], "the PDF under the filter")
need(answers[1]["ok"] and "Hochbeet" in answers[1]["ok"]["text"], "the DOCX under the filter")
need(answers[2]["ok"] and "Rechnung" in answers[2]["ok"]["text"], "a text file under the filter")
need(answers[3]["err"] and answers[3]["ok"] is None, "a missing file is its own error")
PY
if grep -aq "PANIC" "$LOG"; then echo "RED: the kernel panicked"; tail -20 "$LOG"; exit 1; fi
PID="$(cat "$RUN_DIR/worker.pid")"
if grep -aEq "seccomp filter\.attach pid=$PID tid=$PID .*program=ctxd" "$LOG"; then
    echo "ok   the kernel logged the worker's (pid $PID) seccomp filter"
else
    echo "RED: the worker (pid $PID) attached no seccomp filter"
    grep -a "seccomp" "$LOG" | tail -5
    exit 1
fi
echo "ctxd's extract worker under its filter on V2: green"

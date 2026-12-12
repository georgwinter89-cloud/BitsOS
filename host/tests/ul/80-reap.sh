#!/bin/bash
# slow
# W67-4: init (PID 1) collects an orphan on BitsOS, one normal boot with MCP: MCP's run starts a shell that leaves a
# `sleep 3` behind and ends, so the sleep is handed to init (ppid 1); once it ends it leaves the process table (no
# zombie under init) and init's log names it (`init: reaped pid <pid> (exit 0)`). On 03.12. nine zombies of Brave
# stood under init in the Steam jam. This is the harvest thread on BitsOS's own kernel: waitid(P_ALL, WEXITED |
# WNOWAIT) as PID 1, then wait4 under the spawn lock, and the round naming what the thread took
# (user/init/src/harvest.rs, reap.rs). That the thread sleeps after ECHILD until the round's wake is the host test
# user/init/tests/idle.rs: in a booted system init always has children, so this boot never meets it.
# proves: an orphan handed to init on BitsOS is collected (no zombie stays under PID 1) and init names it, which fails if init's harvest does not start, if its waitid as PID 1 does not wake on BitsOS's kernel, or if the round drops what the thread collected
# run: fullrun
# vcpus: 2
# mem: 2G
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
# shellcheck source=host/tests/mcp/lib.bash
. host/tests/mcp/lib.bash
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/ul-80-reap}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
HERE="$(pwd)/host/tests/ul"
LO="${BITSOS_PORT_LO:-28500}"
FWD=$((LO + 100))
TOKEN="w67-reap-token-5b2e"
LOG="$RUN_DIR/serial.log"
NAME="${BITSOS_LANE:-UL}-reap"
fail() { echo "RED: $*"; exit 1; }

mcp_image --name "$NAME" --config-extra "token=$TOKEN;mcp_port=8765;loglevel=info" > "$RUN_DIR/image.txt" 2>&1 \
    || fail "the image did not build (see $RUN_DIR/image.txt)"
# A QEMU left over from an earlier run of this script (killed wrapper) still holds the port.
stop_qemu "$NAME"
rm -f "$LOG"
cargo xtask qemu --name "$NAME" --net virtio --hostfwd "$FWD:8765" --timeout 300 --serial-log "$LOG" > "$RUN_DIR/qemu.out" 2>&1 &
QPID=$!
cleanup() { stop_run "$QPID" "$NAME"; }
trap cleanup EXIT

python3 -I "$HERE/reap_check.py" "$FWD" "$TOKEN" "$LOG" || fail "the check failed"
grep -aq "PANIC" "$LOG" && fail "a panic"
grep -aq "$TOKEN" "$LOG" && fail "the token appears in the log (R8i)"
echo "ul reap: green (an orphan under init leaves the process table and init names it)"

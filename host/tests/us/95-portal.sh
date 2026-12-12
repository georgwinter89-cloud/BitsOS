#!/bin/bash
# slow
# Wave 62: the person's session bus and the file dialog's portal as init starts them on V2's own kernel, checked as
# the person runs programs: through MCP `run` (uid 1000) portal_check.py finds portald's bus at
# /run/user/1000/session/bus (0600 in a 0700 folder, nothing else there), portald running as uid 1000, the other
# portals answering "unknown" at once, no name ownable but the portal's, and Chromium's calls getting version 4 and
# the predicted Request; with no window of the asking program the request ends with response 2 at once. The dialog
# round trip against a fake dialog and a client of uid 1001 are the ktest db.portal; the programs are the Mini-PC's
# (plan/guides/dateidialog.md). Port: lane range + 95 (MCP forward).
# proves: init starts portald as uid 1000 with its bus 0600 in a 0700 folder of the person's runtime folder, other portals answer unknown at once, no name but the portal's can be owned and a request without a window ends with response 2
# run: gate
# vcpus: 2
# mem: 2G
set -eu
export LC_ALL=C
command -v python3 >/dev/null || { echo "RED: python3 missing"; exit 1; }
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/us-95-portal}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
LO="${BITSOS_PORT_LO:-25500}"
FWD=$((LO + 95))
TOKEN="us-portal-scenario-token-62b1"
LOG="$RUN_DIR/serial.log"
NAME=us-portal
export BITSOS_KTEST_RUN="${BITSOS_KTEST_RUN:-us/95-portal}"
# shellcheck source=host/tests/mcp/lib.bash
. host/tests/mcp/lib.bash

QPID=""
trap 'stop_run "$QPID" "$NAME"' EXIT
mcp_image --name "$NAME" --config-extra "token=$TOKEN;mcp_port=8765;loglevel=info;nvme_write=off;data_img_mb=64"
rm -f "$LOG"
cargo xtask qemu --name "$NAME" --net virtio --hostfwd "$FWD:8765" --timeout 900 --smp 2 --mem 2G --serial-log "$LOG" \
    > "$RUN_DIR/qemu.out" 2>&1 &
QPID=$!
python3 -I host/tests/us/portal_check.py "$FWD" "$TOKEN"
if grep -aq "PANIC" "$LOG"; then echo "RED: the kernel panicked"; tail -20 "$LOG"; exit 1; fi
echo "GREEN: the session bus and the portal as init starts them"

#!/bin/bash
# slow
# WZ (wave 61, build rule 11): BitsOS's own programs as the normal user. A QEMU boot with MCP and a 256 MiB data.img
# (so /data/home/1000 is there); user_start.py proves that `run` starts programs as uid 1000 and then starts every
# line of user/tools/uid-cases.txt that way: the exit code, stderr (no crash, no refusal it did not expect) and the
# lines a program must print. Its own home and /tmp are written, the root-owned /data is refused. No screen, no key,
# no picture. The big foreign programs run the same check on the Mini-PC (host/tests/minipc/user-start.sh).
# Port: lane range + 120 (MCP forward).
# proves: BitsOS's own programs started as uid 1000 end with the exit code and stderr the table says, write the user's home and /tmp, and are refused in the root-owned /data
# run: gate
# vcpus: 2
# mem: 2G
set -eu
export LC_ALL=C
command -v python3 >/dev/null || { echo "RED: python3 missing"; exit 1; }
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/ab-40-user-start}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
LO="${BITSOS_PORT_LO:-23500}"
FWD=$((LO + 120))
export BITSOS_TOKEN="wz-user-start-token-41c7"
LOG="$RUN_DIR/serial.log"
NAME=ab-userstart
# shellcheck source=host/tests/mcp/lib.bash
. host/tests/mcp/lib.bash

QPID=""
trap 'stop_run "$QPID" "$NAME"' EXIT
mcp_image --name "$NAME" --config-extra "token=$BITSOS_TOKEN;mcp_port=8765;loglevel=info;nvme_write=off;data_img_mb=256"
rm -f "$LOG"
cargo xtask qemu --name "$NAME" --net virtio --hostfwd "$FWD:8765" --timeout 900 --smp 2 --mem 2G --serial-log "$LOG" \
    > "$RUN_DIR/qemu.out" 2>&1 &
QPID=$!
python3 -I host/tests/ab/user_start.py "127.0.0.1:$FWD" user/tools/uid-cases.txt --wait 300
if grep -aq "PANIC" "$LOG"; then echo "RED: the kernel panicked"; tail -20 "$LOG"; exit 1; fi
echo "PASS: BitsOS's own programs as uid 1000 end as user/tools/uid-cases.txt says"

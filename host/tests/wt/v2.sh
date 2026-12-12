#!/usr/bin/env bash
# helper: run by hand or by the desk (README.md); it measures and judges nothing
# WT (step 57a): winetest on V2 in QEMU with the staged Wine tree (V2_STICK_TREES=wine, the image CachyOS's half runs
# the same tree from), a data volume of 4095 MB (the Windows folder, winetest's unpacked tests, the reports), MCP
# over the lane's hostfwd and a plain HTTP server on 127.0.0.1 that the guest reaches as 10.0.2.2 (QEMU's user
# network) for winetest and the loop. wt_v2.py drives it; the rows come back into OUT/rows.tsv.
# The image is kept: a second call with the same NAME boots it again and the loop goes on where it stopped (its work
# folder lives on the data volume); delete target/xtask/NAME.img to start afresh.
# Usage: v2.sh WINETEST.EXE OUT LIST [NAME]
set -euo pipefail
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
[ $# -ge 3 ] || { echo "usage: v2.sh WINETEST.EXE OUT LIST [NAME]"; exit 2; }
EXE=$(realpath "$1"); OUT=$(realpath -m "$2"); LIST=$(realpath "$3"); NAME=${4:-wt-v2}
# shellcheck source=host/tests/lib-wait.bash
. host/tests/lib-wait.bash
# shellcheck source=host/tests/mcp/lib.bash
. host/tests/mcp/lib.bash
command -v python3 >/dev/null || { echo "RED: python3 missing on this host"; exit 1; }
# host/tests/wt/ runs on lane us's ports (testreg/owner.rs).
LO=${BITSOS_PORT_LO:-$(nice -n 19 cargo xtask lane-range us | cut -d- -f1)}
FWD=$((LO + 60)) HTTP=$((LO + 61))
TOKEN="wt-winetest-$(od -An -N8 -tx1 /dev/urandom | tr -d ' \n')"
mkdir -p "$OUT/srv"
cp "$EXE" "$OUT/srv/winetest.exe"; cp "$LIST" "$OUT/srv/list.txt"; cp host/tests/wt/wt-loop.sh "$OUT/srv/"
SPID="" QPID=""
cleanup() {
  [ -z "$QPID" ] || stop_run "$QPID" "$NAME"
  [ -z "$SPID" ] || { kill "$SPID" 2>/dev/null || true; wait "$SPID" 2>/dev/null || true; }
}
trap cleanup EXIT
python3 -I -m http.server "$HTTP" --bind 127.0.0.1 --directory "$OUT/srv" >"$OUT/http.log" 2>&1 &
SPID=$!
if [ ! -f "target/xtask/$NAME.img" ]; then
  V2_STICK_TREES=wine mcp_image --name "$NAME" --config-extra "token=$TOKEN;mcp_port=8765;loglevel=info;data_img_mb=4095;nvme_write=off" \
    >"$OUT/image.out" 2>&1 || { tail -20 "$OUT/image.out"; echo "RED: image $NAME"; exit 1; }
  echo "$TOKEN" >"$OUT/token"
else
  [ -s "$OUT/token" ] || { echo "RED: target/xtask/$NAME.img exists but $OUT/token does not (delete the image to start afresh)"; exit 1; }
  TOKEN=$(cat "$OUT/token")
  echo "wt: booting the kept image target/xtask/$NAME.img again (the loop goes on where it stopped)"
fi
# Memory first (the gate has priority): QEMU starts only with 6 GB available.
for _ in 1 2 3 4 5 6; do
  timeout 600 sh -c 'until [ "$(awk "/^MemAvailable:/{print int(\$2/1048576)}" /proc/meminfo)" -ge 6 ]; do sleep 30; done' && break
done
[ "$(awk '/^MemAvailable:/{print int($2/1048576)}' /proc/meminfo)" -ge 6 ] || { echo "RED: less than 6 GB available after an hour"; exit 1; }
stop_qemu "$NAME"
# The run ends with the loop (wt_v2.py ends on no progress); the ceiling is MCP's own longest call, a day.
# A USB keyboard and QMP: root's part is typed at the console shell (MCP's run is uid 1000).
rm -f "$OUT/serial.log" "$OUT/v2.qmp"
nice -n 19 cargo xtask qemu --name "$NAME" --net virtio --hostfwd "$FWD:8765" --mem 6G --smp 4 --timeout 86400 \
  --serial-log "$OUT/serial.log" -- -machine i8042=off -device qemu-xhci,id=xb -device usb-kbd,bus=xb.0,port=1,id=kbd1 \
  -qmp "unix:$OUT/v2.qmp,server=on,wait=off" >"$OUT/qemu.out" 2>&1 &
QPID=$!
nice -n 19 python3 -I host/tests/wt/wt_v2.py "$FWD" "$TOKEN" "$OUT/v2.qmp" "$OUT" "$HTTP" bitsos-v2 "$QUIET_S" | tee "$OUT/v2.txt"
[ "${PIPESTATUS[0]}" = 0 ] || { grep -a "PANIC\|init: " "$OUT/serial.log" | tail -20; echo "RED: the V2 run did not finish (log $OUT/v2.txt)"; exit 1; }
nice -n 19 python3 -I host/tests/wt/wt_rows.py "$OUT/v2/work" >"$OUT/rows.tsv"
echo "wt: rows: $OUT/rows.tsv ($(($(wc -l <"$OUT/rows.tsv") - 1)) units)"

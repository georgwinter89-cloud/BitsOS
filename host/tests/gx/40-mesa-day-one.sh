#!/bin/bash
# slow
# Wave 47 (MS): Mesa's first day on the RX 9070 XT, against the fake card, in QEMU. The run is the ktests'
# Run("gx/40-mesa-day-one"): gx.rdna4.ms.up brings the fake card up through the boot's own start (cardboot::spawn, the chain, the
# runtime, the job half, the backend, the proof, renderD128 at 0000:04:00.0) and leaves it up; then over MCP the
# real programs BitsOS ships: libdrm 2.4.134's tests (host/tests/dr/libdrm, static), and from the Mesa tree (Arch's
# Mesa 26 with radeonsi, the manifest's `tree mesa`) `eglinfo -B` and `peglgears` (EGL pbuffer, no window system),
# each under host/tests/gm/tools/drmtrace.c; gx.rdna4.ms.down at the end looks at what they left. The fake runs no
# shader: the jobs end and their fences signal, nothing is drawn (host/tests/gx/v2_mesa_day1.py says what each
# step checks). The image carries the Mesa tree (V2_STICK_TREES=mesa: the desktop's own piece, CONTRACTS section 4)
# and is a release build, as the Gaming-PC boots one (the ktests run on MCP's 64 KiB request thread).
# Never on the host's own GPU: nothing here opens a render node of this machine.
# proves: the fake RX 9070 XT comes up through the boot's own start, and libdrm's tests, eglinfo and peglgears from the Mesa tree run on it over MCP with their jobs ending
# run: gate
# vcpus: 4
# mem: 4G
set -euo pipefail
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
ROOT=$PWD
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/gx-40-mesa-day-one}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
LO="${BITSOS_PORT_LO:-27000}"
FWD=$((LO + 140))
TOKEN="ms47-scenario-token-9e3c"
NAME="${BITSOS_LANE:-gx}-mesa1"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$ROOT/target}
LOG="$RUN_DIR/serial.log"
STAGE=$(awk '$1 == "tree" && $2 == "mesa" { sub(/^host:/, "", $3); print $3 }' user/packaging/manifest.txt)
[ -n "$STAGE" ] && [ -x "$STAGE/run" ] && [ -f "$STAGE/lib/dri/radeonsi_dri.so" ] && [ -x "$STAGE/bin/peglgears" ] \
    || { echo "RED: no staged Mesa tree with radeonsi and peglgears at '$STAGE' (the manifest's tree mesa)"; exit 1; }
cmp -s "$STAGE/run" user/ports/mesa/bitsos/run || { echo "RED: $STAGE/run is older than user/ports/mesa/bitsos/run: stage again"; exit 1; }

bash host/tests/dr/libdrm/build.sh "$RUN_DIR/libdrm" > "$RUN_DIR/libdrm-build.txt" 2>&1 \
    || { tail -5 "$RUN_DIR/libdrm-build.txt"; echo "RED: libdrm's tests did not build"; exit 1; }
W="-O2 -Wall -Wextra -Werror"
gcc $W -shared -fPIC -I/usr/include/libdrm -o "$RUN_DIR/drmtrace.so" host/tests/gm/tools/drmtrace.c -ldl -lpthread

V2_STICK_TREES=mesa mcp_image --release --name "$NAME" \
    --config-extra "token=$TOKEN;mcp_port=8765;loglevel=warn,gx=info,drm=debug;ktest_run=gx/40-mesa-day-one" \
    > "$RUN_DIR/image.txt" 2>&1 || { tail -20 "$RUN_DIR/image.txt"; echo "RED: no image"; exit 1; }
ESP=$CARGO_TARGET_DIR/xtask/esp-$NAME
IMG=$CARGO_TARGET_DIR/xtask/$NAME.img
[ -x "$ESP/BITSOS2/mesa/run" ] || { echo "RED: the image has no Mesa tree"; exit 1; }
rm -rf "$ESP/BITSOS2/gxms"
mkdir "$ESP/BITSOS2/gxms"
cp "$RUN_DIR/libdrm/libdrm-info" "$RUN_DIR/libdrm/libdrm-bo" "$RUN_DIR/libdrm/libdrm-cs" "$RUN_DIR/drmtrace.so" "$ESP/BITSOS2/gxms/"
bytes=$(du -sb "$ESP" | cut -f1)
kib=$(( (bytes + bytes / 4 + (64 << 20)) / 1048576 * 1024 ))
rm -f "$IMG"
mkfs.fat -F 32 -n BITSOS -C "$IMG" "$kib" > /dev/null
mcopy -s -i "$IMG" "$ESP/EFI" "$ESP/BITSOS2" ::/

qemu_pid() {
    local pf="$CARGO_TARGET_DIR/xtask/qemu-$NAME.pid" pid
    [ -f "$pf" ] || return 0
    pid="$(head -1 "$pf" 2>/dev/null || true)"
    case "$pid" in ''|*[!0-9]*) return 0 ;; esac
    if tr '\0' ' ' < "/proc/$pid/cmdline" 2>/dev/null | grep -Eq -- "-name v2-[A-Za-z0-9]+-$NAME( |$)"; then echo "$pid"; fi
}
QPID=""
stop() {
    local pid
    if [ -n "$QPID" ]; then kill "$QPID" 2>/dev/null || true; fi
    pid="$(qemu_pid)"
    if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
    if [ -n "$QPID" ]; then wait "$QPID" 2>/dev/null || true; fi
    rm -f "$CARGO_TARGET_DIR/xtask/qemu-$NAME.pid"
}
trap stop EXIT
rm -f "$LOG" "$RUN_DIR/ktest.txt"
cargo xtask qemu --name "$NAME" --mem 4G --net virtio --hostfwd "$FWD:8765" --timeout 2400 --serial-log "$LOG" \
    -- -smp 4 > "$RUN_DIR/qemu.out" 2>&1 &
QPID=$!
python3 -I host/tests/gx/v2_mesa_day1.py "$FWD" "$TOKEN" "$RUN_DIR" host/tests/dr/fixtures
if grep -aq "PANIC" "$LOG"; then echo "RED: the kernel panicked"; grep -a -A5 "PANIC" "$LOG" | head -20; exit 1; fi
if grep -aq "lock.violation" "$LOG"; then echo "RED: a lock order violation"; grep -a "lock.violation" "$LOG" | head -5; exit 1; fi
echo "GREEN: libdrm and radeonsi on the fake RX 9070 XT: the answers are Linux's, the jobs end, everything comes back"

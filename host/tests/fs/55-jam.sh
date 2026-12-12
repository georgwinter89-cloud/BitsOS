#!/bin/bash
# slow
# time-limit: 2400
# W67 (JM): the Steam jam of 03.12.2026 (release 192) in QEMU. /data is ext4 on the bitsvol pool in the stick's
# data.img; /bin/fs-jam (host/tests/fs/progs/fs-jam.c) first writes a file larger than the guest's memory (the page
# cache full, reclaim running), then 16 threads of one program create, write, rename over, time-stamp, chmod and
# remove files in one folder at 28 MB/s with a shared mapping, while a second process (the "desktop") creates,
# stats, renames and removes a small file of its own on /data again and again. jam_check.py reads the waits the
# kernel traced (trace.lock_wait over 5 ms, trace.lock_hold: who held the lock, where it took it, what it did) and
# the counters, and judges the jam by progress: the traced waits on vfs.sb.ns summed per writer step, and the desktop's
# calls per 1000 writer steps. It also wants no program ended for memory, every call successful, and the longest
# single waits on vfs.sb.ns, ext4.vol, mm.as and bitsvol.pool and desktop calls within QEMU-generous bounds
# (CONTRACTS section 4: wall-clock limits are judged on real hardware; below bitsvol lies a FAT image on an emulated
# USB stick whose commits take seconds). jam_check.py has the numbers before and after wave 67's fixes. Ports: lane
# range + 70.
# proves: without wave 67's fixes the jam's name changes queue behind the device: the waits on vfs.sb.ns summed 14 to 16 ms per writer step (bound 5) and the desktop process finished 44 to 48 calls per 1000 writer steps (bound at least 55); a full page cache that ends a desktop service for memory fails it too
# run: fullrun
# vcpus: 8
# mem: 2G
# judges-time
set -eu
export LC_ALL=C
for t in python3; do command -v $t >/dev/null || { echo "RED: $t missing"; exit 1; }; done
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/fs-55-jam}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
LO="${BITSOS_PORT_LO:-24000}"
FWD=$((LO + 70))
TOKEN="w67-jam-scenario-token-5a3e"
LOG="$RUN_DIR/serial.log"
NAME=fs-jam
MEM=2G
# The fill is larger than MEM (the cache full), the data volume holds it and the jam's files.
FILL_MIB=2600
DATA_MB=4095

QPID=""
stop() {
    [ -n "$QPID" ] && kill "$QPID" 2>/dev/null || true
    pf="target/xtask/qemu-$NAME.pid"
    if [ -f "$pf" ]; then
        pid="$(head -1 "$pf")"
        if tr '\0' ' ' < "/proc/$pid/cmdline" 2>/dev/null | grep -Eq -- "-name v2-[A-Za-z0-9]+-$NAME( |$)"; then kill "$pid" 2>/dev/null || true; fi
    fi
    [ -n "$QPID" ] && wait "$QPID" 2>/dev/null || true
    rm -f "target/xtask/$NAME.img"
}
trap stop EXIT

# Only the waits over 5 ms are traced, into rings large enough for the run (an overwritten entry is red below).
mcp_image --name "$NAME" --config-extra "token=$TOKEN;mcp_port=8765;loglevel=info;nvme_write=off;data_img_mb=$DATA_MB;trace_lock_us=5000;trace_buf=1M"
IMG="target/xtask/$NAME.img"
[ -f "$IMG" ] || { echo "RED: no image $IMG"; exit 1; }
rm -f "$LOG"
cargo xtask qemu --name "$NAME" --net virtio --hostfwd "$FWD:8765" --timeout 1100 --smp 8 --mem "$MEM" --serial-log "$LOG" \
    > "$RUN_DIR/qemu.out" 2>&1 &
QPID=$!
python3 -I host/tests/fs/jam_check.py "$FWD" "$TOKEN" "$RUN_DIR" "$FILL_MIB"
if grep -aq "PANIC" "$LOG"; then echo "RED: the kernel panicked"; tail -20 "$LOG"; exit 1; fi
echo "GREEN: the jam ran against a full cache: the name changes and the desktop kept their pace, no program was ended for memory"

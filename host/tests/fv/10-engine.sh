#!/bin/bash
# slow
# Wave 60 FE: the file view's engine (user/lib/files) on V2's own kernel, as the person runs it: through MCP `run`
# (uid 1000, outside any tree) its test program /bin/bitsfiles-check works on a folder of /data (ext4 in the
# stick's data.img) and on a FAT volume, the boot stick's \BITSOS2\home (the FAT folder uid 1000 may write; V2
# mounts no second FAT disk yet, so a stick pulled out during a copy is not tried here). It checks the listing,
# that V2's FAT folds case as the engine does, the case meeting found first and asked, replace and delete into the
# kernel's Papierkorb on both, cancel in the middle of a file, moves both ways, statx's birth time, the watch and
# the drives; wave 61: the six pinned folders the kernel made in the home (the person's, written as uid 1000), the
# removals named "Dateiansicht" in the Papierkorb (the assistant's way stays "rm"), a delete in /tmp that deletes
# nothing before the yes, and "Name - Kopie" on FAT in a Windows room. engine_check.py then restores both entries
# through /dev/bitsos/papierkorb and reads them in `bits papierkorb liste`. Ports: lane range + 10 (MCP forward).
# proves: the file view's engine on V2 as uid 1000 finds FAT case meetings first, replaces and deletes into the kernel's Papierkorb on ext4 and FAT (restorable, named Dateiansicht), cancels without a half file, moves both ways, finds the six home folders as the person's and deletes in /tmp only after the yes
# run: fullrun
# vcpus: 2
# mem: 2G
set -eu
export LC_ALL=C
for t in python3 mcopy mkfs.fat; do command -v $t >/dev/null || { echo "RED: $t missing"; exit 1; }; done
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/fv-10-engine}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
LO="${BITSOS_PORT_LO:-25500}"
FWD=$((LO + 10))
TOKEN="fv-engine-scenario-token-60e1"
LOG="$RUN_DIR/serial.log"
NAME=fv-engine
export BITSOS_KTEST_RUN="${BITSOS_KTEST_RUN:-fv/10-engine}"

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

mcp_image --name "$NAME" --config-extra "token=$TOKEN;mcp_port=8765;loglevel=info;nvme_write=off;data_img_mb=64"
IMG="target/xtask/$NAME.img"
[ -f "$IMG" ] || { echo "RED: no image $IMG"; exit 1; }
# Room for data.img (64 MiB), the copies onto the stick and the 512 MiB V2 keeps free: the FAT image made anew from
# xtask's ESP tree, larger.
kib=$(( $(stat -c %s "$IMG") / 1024 + 700 * 1024 ))
rm -f "$IMG"
mkfs.fat -F 32 -n BITSOS -C "$IMG" "$kib" > /dev/null
mcopy -s -i "$IMG" "target/xtask/esp-$NAME/EFI" "target/xtask/esp-$NAME/BITSOS2" ::/
rm -f "$LOG"
cargo xtask qemu --name "$NAME" --net virtio --hostfwd "$FWD:8765" --timeout 900 --smp 2 --mem 2G --serial-log "$LOG" \
    > "$RUN_DIR/qemu.out" 2>&1 &
QPID=$!
python3 -I host/tests/fv/engine_check.py "$FWD" "$TOKEN" "$RUN_DIR"
if grep -aq "PANIC" "$LOG"; then echo "RED: the kernel panicked"; tail -20 "$LOG"; exit 1; fi
echo "GREEN: the file view's engine on V2: FAT meetings, the Papierkorb on ext4 and FAT, cancel, moves"

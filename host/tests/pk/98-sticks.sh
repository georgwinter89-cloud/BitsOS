#!/bin/bash
# Sticks (Georg 28.11.2026) on an image file of this run only: a second USB disk "stick.img" (MBR, one FAT32
# partition labelled "MEIN STICK", serial 1A2B-3C4D, gruss.txt on it) beside the boot stick, CONFIG.TXT
# usb_msd_write=on. ktest ul.sticks (crates/userland/src/ktests/sticks.rs): the kernel mounts it at
# /media/MEIN STICK as the person's (uid=1000), /sys/class/block/<dev>/{label,id} say MEIN STICK and 1A2B-3C4D,
# uid 1000 writes bitsos.txt, laufwerke gives it E:, bitseject refuses uid 1000's shell and root (only the file
# view may ask), the kernel's eject refuses while a folder on it is in use, then unmounts, writes back and takes
# the disk off the system, with zuletzt.txt written just before the eject. A third disk "plain.img" (FAT32
# without a label) is mounted at /media/USB-Stick and pulled with QMP device_del when the ktest says
# `ktest.sticks_pull`: its mount, folder and /sys/class/block entry go, and the kernel logs `fat media.gone` for it.
# Afterwards: the partition is fsck.fat-clean and holds bitsos.txt, zuletzt.txt and gruss.txt.
# The file view's click on "Auswerfen" is Georg's to see (the desktop does not run under QEMU).
# proves: a plugged FAT stick is mounted at /media/<label> for the person, shows its label, id and drive letter, is ejected only by the kernel's checked path with everything written (also a file written just before), a stick without a label is mounted at /media/USB-Stick and its pull without ejecting leaves nothing behind, and bitseject refuses anyone but the file view
# run: gate
# vcpus: 2
# mem: 2G
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/pk-98-sticks}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
LOG="$RUN_DIR/serial.log"
SOCK="$RUN_DIR/qmp.sock"
NAME=pk-sticks
BOOT_LINE="BdsDxe: loading"
fail() { echo "RED: $*"; exit 1; }
qmp() { # $1 = JSON command
    python3 -I -c '
import json, socket, sys
s = socket.socket(socket.AF_UNIX); s.settimeout(20); s.connect(sys.argv[1]); f = s.makefile("rw")
f.readline()
for c in ({"execute": "qmp_capabilities"}, json.loads(sys.argv[2])):
    f.write(json.dumps(c) + "\n"); f.flush()
    while True:
        r = json.loads(f.readline())
        if "return" in r or "error" in r:
            break
    if "error" in r:
        sys.exit("qmp: %s" % r)
' "$SOCK" "$1"
}
wait_line() { # $1 = pattern, $2 = log, $3 = seconds
    local n=$(( $3 * 10 ))
    for _ in $(seq 1 "$n"); do grep -aq "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done
    return 1
}

QPID=""
# Only our own processes: the QEMU this xtask started (its pid file) and the xtask itself.
stop_own() {
    if [ -n "$QPID" ] && kill -0 "$QPID" 2>/dev/null; then
        local q; q=$(cat "target/xtask/qemu-$NAME.pid" 2>/dev/null || true)
        if [ -n "$q" ]; then kill "$q" 2>/dev/null || true; fi
        kill "$QPID" 2>/dev/null || true
        wait "$QPID" 2>/dev/null || true
    fi
    QPID=""
}
trap stop_own EXIT

# The stick: 80 MiB, an MBR with one FAT32 (LBA) partition from 1 MiB, the file system made on that range.
STICK="$RUN_DIR/stick.img"
PART="$RUN_DIR/part.img"
rm -f "$STICK" "$PART"
truncate -s 80M "$STICK"
printf 'label: dos\nstart=2048, type=c\n' | sfdisk -q "$STICK"
mkfs.fat -F 32 -s 1 -n "MEIN STICK" -i 1A2B3C4D --offset=2048 "$STICK" $(( 79 * 1024 )) >/dev/null
printf 'Hallo vom Gastgeber\n' > "$RUN_DIR/gruss.txt"
mcopy -i "$STICK@@1M" "$RUN_DIR/gruss.txt" ::/gruss.txt
# The stick without a label (mkfs.fat's "NO NAME"), pulled during the run.
PLAIN="$RUN_DIR/plain.img"
rm -f "$PLAIN"
truncate -s 40M "$PLAIN"
printf 'label: dos\nstart=2048, type=c\n' | sfdisk -q "$PLAIN"
mkfs.fat -F 32 -s 1 -i 5E6F7A8B --offset=2048 "$PLAIN" $(( 39 * 1024 )) >/dev/null

cargo xtask image --name "$NAME" --ktest --config-extra "ktest=ul.sticks;usb_msd_write=on;loglevel=info"
for attempt in 1 2; do
    rm -f "$LOG" "$SOCK"
    cargo xtask qemu --name "$NAME" --timeout 300 --serial-log "$LOG" -- \
        -drive "if=none,id=dstick,format=raw,file=$STICK" \
        -drive "if=none,id=dplain,format=raw,file=$PLAIN" \
        -device qemu-xhci,id=xs \
        -device usb-storage,bus=xs.0,port=1,drive=dstick,removable=on \
        -device usb-storage,id=plain1,bus=xs.0,port=2,drive=dplain,removable=on \
        -qmp "unix:$SOCK,server=on,wait=off" &
    QPID=$!
    for _ in $(seq 1 600); do grep -aq "$BOOT_LINE" "$LOG" 2>/dev/null && break; sleep 0.1; done
    if grep -aq "$BOOT_LINE" "$LOG" 2>/dev/null; then break; fi
    echo "note: attempt $attempt: firmware never reached the boot loader, retrying"
    stop_own
    [ "$attempt" = 2 ] && fail "$NAME never booted"
done
if wait_line "ktest.sticks_pull" "$LOG" 240; then
    qmp '{"execute":"device_del","arguments":{"id":"plain1"}}' || fail "device_del of the stick without a label"
fi
wait "$QPID" || true
QPID=""

grep -a "KTEST\|fat media\.\|fat eject\.\|bitseject\|ktest\.sticks" "$LOG" || true
grep -aq "KTEST ok ul.sticks " "$LOG" || fail "ul.sticks did not pass"
grep -aq "KTEST done passed=.* failed=0" "$LOG" || fail "ktests not green"
grep -aq "fat media.mounted .*point=\"/media/MEIN STICK\" .*rw=true" "$LOG" || fail "no read-write mount of the stick in the log"
grep -aq "fat eject.busy " "$LOG" || fail "the eject in use was not refused by the kernel"
grep -aq "fat media.ejected .*removed=true" "$LOG" || fail "the stick was not taken off the system"
grep -aq "ktest.sticks_ejected" "$LOG" || fail "the ktest did not reach the eject's end"
grep -aq "fat media.gone .*point=/media/USB-Stick " "$LOG" || fail "the pulled stick was not unmounted as pulled"
grep -aq "fat media.gone .*MEIN STICK" "$LOG" && fail "the ejected stick counted as pulled without ejecting"
# The partition as the eject left it: clean, both files on it, the boot sector untouched (still its label).
dd if="$STICK" of="$PART" bs=512 skip=2048 status=none
FSCK=$(fsck.fat -n "$PART" 2>&1) || fail "fsck.fat -n is not clean on the stick: $FSCK"
echo "$FSCK"
echo "$FSCK" | grep -q "Free cluster summary" && fail "FSInfo left unknown or wrong: $FSCK"
[ "$(mtype -i "$PART" ::/bitsos.txt)" = "von BitsOS geschrieben" ] || fail "bitsos.txt missing or wrong on the stick"
[ "$(mtype -i "$PART" ::/zuletzt.txt)" = "kurz vor dem Auswerfen" ] || fail "zuletzt.txt, written just before the eject, missing or wrong on the stick"
[ "$(mtype -i "$PART" ::/gruss.txt)" = "Hallo vom Gastgeber" ] || fail "gruss.txt changed"
mtype -i "$PART" ::/noch.txt >/dev/null 2>&1 && fail "noch.txt was removed, yet it is on the stick"
[ "$(blkid -p -o value -s LABEL "$PART")" = "MEIN STICK" ] || fail "the stick's label changed"
if grep -aq "PANIC\|lock.violation" "$LOG"; then
    fail "a failure line in the log"
fi
echo "pk-98-sticks: green"

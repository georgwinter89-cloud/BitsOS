#!/bin/bash
# MM-9: page-cache reclaim with a small RAM, booted from a stick image (busybox on its FAT volume at /boot).
# mm.reclaim.pressure fills the memory with a file's pages, then writes more program memory than is free: no
# allocation fails, the cache shrinks, the file reads right again. mm.reclaim.mapped_exec maps busybox from
# the stick like a program's text and keeps reading the same bytes under the same pressure (its unmapped pages
# are reclaimed and read again from the stick). mm.reclaim.dirty_pressure does the same with half the file dirty.
# 1G is the only size (DO1-19, Georg 01.12.): a boot that does not end its ktests there is red (no fallback).
# proves: with 1G of RAM the page cache shrinks under program memory: no allocation fails, the file reads right, mapped and dirty pages are reclaimed and read again
# run: fullrun
# vcpus: 2
# mem: 1G
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/mm-60-reclaim}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
NAME=mm-reclaim
TESTS="mm.reclaim."
fail() { echo "RED: $*"; exit 1; }

cargo xtask image --name "$NAME" --ktest --config-extra "ktest=$TESTS;loglevel=info"
mdir -i "target/xtask/$NAME.img" ::/BITSOS2/bin > /dev/null 2>&1 || fail "no \\BITSOS2\\bin on the stick image: mm.reclaim.mapped_exec has no busybox to map"

MEM=1G
LOG="$RUN_DIR/serial-$MEM.log"
rm -f "$LOG"
cargo xtask qemu --name "$NAME" --mem "$MEM" --timeout 240 --serial-log "$LOG" || true
grep -aq "KTEST done" "$LOG" || fail "no KTEST done line with $MEM"
grep -a "KTEST\|ktest.reclaim\|kswapd\.\|reclaim.direct_failed" "$LOG" || true
grep -aq "KTEST done passed=[0-9]* failed=0" "$LOG" || fail "mm.reclaim ktests not green ($MEM)"
if grep -aq "KTEST FAIL\|KTEST PANIC" "$LOG"; then fail "mm.reclaim ($MEM)"; fi
grep -aq "KTEST ok mm.reclaim.pressure" "$LOG" || fail "the pressure test did not run with $MEM"
grep -aq "KTEST ok mm.reclaim.dirty_pressure" "$LOG" || fail "the dirty pressure test did not run with $MEM"
grep -aq "KTEST ok mm.reclaim.mapped_exec" "$LOG" || fail "the mapped busybox test did not run with $MEM (no /boot?)"
grep -aq "reclaim.direct_failed" "$LOG" && fail "an allocation failed after reclaim ($MEM)"
echo "mm reclaim (1G): green"

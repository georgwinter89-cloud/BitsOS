#!/bin/bash
# FS-13b: the start-up preload with a small RAM. fs.preload.reclaim reads a file larger than free memory with
# the service's floor (a quarter of RAM): the pass stops at the floor (memory); then program memory beyond what
# is free: no allocation fails, reclaim takes the preloaded pages nobody used first (the read file and the used
# preloaded page stay), and a pass budget made before the spike stops with "reclaim". The other fs.preload.*
# ktests run in the same boot. 1G as mm/60-reclaim.sh, the only size (DO1-19, Georg 01.12.): a boot that does not
# end its ktests there is red (no fallback).
# proves: with a small RAM the start-up preload stops at its floor, reclaim takes the unused preloaded pages first, and no allocation fails
# run: fullrun
# vcpus: 2
# mem: 1G
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/fs-53-preload-reclaim}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
NAME=fs-preload-reclaim
TESTS="fs.preload."
fail() { echo "RED: $*"; exit 1; }

cargo xtask image --name "$NAME" --ktest --config-extra "ktest=$TESTS;loglevel=info"

run() { # $1 = memory
    local log="$RUN_DIR/serial-$1.log"
    rm -f "$log"
    cargo xtask qemu --name "$NAME" --mem "$1" --timeout 240 --serial-log "$log" || true
    grep -aq "KTEST done" "$log"
}

MEM=1G
run "$MEM" || fail "no KTEST done line with $MEM"
LOG="$RUN_DIR/serial-$MEM.log"
echo "fs preload reclaim: ran with -m $MEM"
grep -a "KTEST\|ktest.preload_reclaim\|kswapd\.\|reclaim.direct_failed" "$LOG" || true
grep -aq "KTEST done passed=[0-9]* failed=0" "$LOG" || fail "fs.preload ktests not green ($MEM)"
if grep -aq "KTEST FAIL\|KTEST PANIC" "$LOG"; then fail "fs.preload ($MEM)"; fi
grep -aq "KTEST ok fs.preload.reclaim" "$LOG" || fail "the preload reclaim test did not run with $MEM"
grep -aq "reclaim.direct_failed" "$LOG" && fail "an allocation failed after reclaim ($MEM)"
echo "fs preload reclaim (1G): green"

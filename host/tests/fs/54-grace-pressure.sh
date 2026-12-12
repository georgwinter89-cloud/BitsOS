#!/bin/bash
# PF-5: memory that waits for a grace period never turns into a false out-of-memory, with a small RAM.
# fs.pf5.pressure takes the frames until 8 MiB stay free, then writes a 16 MiB tmpfs file and punches it 40
# times while lockless readers keep sections open: every round's pages come from the frames the last punch left
# waiting (or from reclaim). No write fails, no allocation fails after reclaim, no bounded wait runs out, nothing
# leaks. The other fs.pf5.* ktests run in the same boot. 1G as mm/60-reclaim.sh, the only size (DO1-19,
# Georg 01.12.): a boot that does not end its ktests there is red (no fallback).
# proves: with a small RAM memory waiting for a grace period never becomes a false out-of-memory: no write or allocation fails, no bounded wait runs out, nothing leaks
# run: fullrun
# vcpus: 4
# mem: 1G
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/fs-54-grace-pressure}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
NAME=fs-grace-pressure
TESTS="fs.pf5."
fail() { echo "RED: $*"; exit 1; }

cargo xtask image --name "$NAME" --ktest --config-extra "ktest=$TESTS;loglevel=info"

run() { # $1 = memory
    local log="$RUN_DIR/serial-$1.log"
    rm -f "$log"
    cargo xtask qemu --name "$NAME" --mem "$1" --timeout 240 --serial-log "$log" -- -smp 4 || true
    grep -aq "KTEST done" "$log"
}

MEM=1G
run "$MEM" || fail "no KTEST done line with $MEM"
LOG="$RUN_DIR/serial-$MEM.log"
echo "fs grace pressure: ran with -m $MEM"
grep -a "KTEST\|fs.pf5.pressure\|grace\.\|reclaim.direct_failed" "$LOG" || true
grep -aq "KTEST done passed=[0-9]* failed=0" "$LOG" || fail "fs.pf5 ktests not green ($MEM)"
if grep -aq "KTEST FAIL\|KTEST PANIC" "$LOG"; then fail "fs.pf5 ($MEM)"; fi
grep -aq "KTEST ok fs.pf5.pressure" "$LOG" || fail "the pressure test did not run with $MEM"
grep -aq "reclaim.direct_failed" "$LOG" && fail "an allocation failed after reclaim ($MEM)"
grep -aq "grace.wait_timeout\|grace.stalled" "$LOG" && fail "a grace period was held too long ($MEM)"
echo "fs grace pressure (1G): green"

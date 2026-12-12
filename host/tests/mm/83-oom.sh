#!/bin/bash
# slow
# time-limit: 600
# MEMCRASH row 2: allocations too small to fail. A program holds nearly all of 1 GiB, then a kernel thread takes
# 96 MiB of 28 KiB heap blocks: none may fail, the OOM killer must end the program (crates/proc/src/oom_ktest.rs).
# The same for a program's own page faults (overcommit mode 0, crates/proc/src/oom_fault_ktest.rs): copy-on-write
# and page-table faults go on after the OOM killer ended the hog; a program that is itself the victim ends with
# SIGKILL, never SIGSEGV.
# proves: small kernel allocations and user page faults never fail when memory is full: the OOM killer ends a program instead
# run: gate
# vcpus: 4
# mem: 1G
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/mm-83-oom}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
NAME="${BITSOS_LANE:-mm}-oom"
LOG="$RUN_DIR/serial.log"
fail() { echo "RED: $*"; exit 1; }

cargo xtask image --name "$NAME" --ktest --config-extra "ktest=mm.oom.pressure,mm.oom.fault_;ktest_run=mm/83-oom;loglevel=info"
rm -f "$LOG"
cargo xtask qemu --name "$NAME" --smp 4 --mem 1G --timeout 300 --serial-log "$LOG" || true
touch "$LOG"
grep -a "KTEST\|ktest.oom_pressure\|oom\.\|PANIC\|panic" "$LOG" || true
grep -aq "KTEST done passed=[0-9]* failed=0" "$LOG" || fail "mm.oom ktests not green"
if grep -aq "KTEST FAIL\|KTEST PANIC" "$LOG"; then fail "mm.oom"; fi
for t in pressure fault_cow fault_table fault_self fault_no_memory; do
    grep -aq "KTEST ok mm.oom.$t" "$LOG" || fail "mm.oom.$t did not run"
done
echo "mm oom pressure and faults: green"

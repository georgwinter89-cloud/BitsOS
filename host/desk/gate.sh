#!/bin/bash
# The gate of a wave, one at a time through gate.lock:  bash host/desk/gate.sh <worktree> [A|B|both]
#   A: cargo xtask test-host (no QEMU), B: cargo xtask test-qemu, both (the default): cargo xtask test.
# Source host/desk/env.sh <wave> <worktree> <lane> first. No nice: the gate runs in its own systemd user scope with
# a CPU and IO weight ten times the default, so it competes with the wave agents' builds as their better, not their
# lesser (Georg 26.11.: the gate has priority). The log, the host's state and the result records go to
# <results>/<wave>/gate-<part>/ (a repeated run of the same part to gate-<part>-2/ and so on).
set -euo pipefail
. "$(dirname "$0")/lib.sh"
desk_only

GATE_WEIGHT=1000

[ $# -ge 1 ] && [ $# -le 2 ] || die "usage: bash host/desk/gate.sh <worktree> [A|B|both]"
wt=$(cd "$1" 2>/dev/null && pwd) || die "no worktree $1"
part=${2:-both}
case $part in
A) cmd=test-host ;;
B) cmd=test-qemu ;;
both) cmd=test ;;
*) die "the part is A, B or both, not '$part'" ;;
esac
need_env "$wt"
[ -d "$DESK_DIR" ] || die "the desk folder $DESK_DIR is missing (gate.lock lives there)"

exec 9<>"$DESK_DIR/gate.lock"
if ! flock -n 9; then
	echo "desk: waiting for gate.lock: another gate runs ($(lock_holder "$DESK_DIR/gate.lock"))"
fi
lock_take 9 "$DESK_DIR/gate.lock"
# A full run on main uses the same scenario folders, so the same ports, and the host tests' fixed ports.
lock_must_be_free "$DESK_DIR/fullrun.lock" "a full run on main is running; it shares the tests' ports with the gate, so stop it or wait for it first"

dir=$(results_dir "$DESK_WAVE" "gate-$part")
echo "desk: gate $part of wave $DESK_WAVE in $wt: cargo xtask $cmd; results in $dir"
run_recorded "$dir" "$wt" "desk-gate-$DESK_WAVE-$part-$$" "$GATE_WEIGHT" cargo xtask "$cmd"
st=$RUN_STATUS
echo "desk: gate $part of wave $DESK_WAVE: exit $st; log and records in $dir"
exit "$st"

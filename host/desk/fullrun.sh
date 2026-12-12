#!/bin/bash
# The full run of every script on main after a merge, without blocking anything:  bash host/desk/fullrun.sh <commit>
# It runs `cargo xtask fullrun` (no --quick) in its own worktree (default /daten/claude-v2/fullrun, made once with
# the prebuilt trees, later only moved to the commit, so its target cache stays warm), at nice 19 in a user scope of
# CPU and IO weight 10, and never takes gate.lock. One at a time (fullrun.lock). It refuses to start while a gate
# holds gate.lock, and gate.sh refuses while it runs: both use the same scenario folders, so the same ports.
# The log and records go to <results>/main-<short>/fullrun/. In the foreground; the desk puts it in the background.
set -euo pipefail
. "$(dirname "$0")/lib.sh"
desk_only

FULLRUN_WEIGHT=10
FULLRUN_WT=${DESK_FULLRUN_WT:-/daten/claude-v2/fullrun}

[ $# -eq 1 ] || die "usage: bash host/desk/fullrun.sh <commit>"
[ -d "$DESK_DIR" ] || die "the desk folder $DESK_DIR is missing (the locks live there)"
commit=$(git -C "$DESK_CHECKOUT" rev-parse --verify --quiet "$1^{commit}") || die "'$1' names no commit in $DESK_CHECKOUT"
short=${commit:0:8}
echo "desk: full run of $short ($(git -C "$DESK_CHECKOUT" log -1 --format=%s "$commit"))"
git -C "$DESK_CHECKOUT" merge-base --is-ancestor "$commit" main || die "$short is not on main; the full run is for main after a merge"

exec 8<>"$DESK_DIR/fullrun.lock"
flock -n 8 || die "a full run is already running ($(lock_holder "$DESK_DIR/fullrun.lock"))"
lock_take 8 "$DESK_DIR/fullrun.lock"
lock_must_be_free "$DESK_DIR/gate.lock" "a gate holds gate.lock; a full run beside it would share its ports, so start it after the gate"

if [ -e "$FULLRUN_WT" ]; then
	[ -z "$(git -C "$FULLRUN_WT" status --porcelain --untracked-files=no)" ] || die "$FULLRUN_WT has changes of its own; look at them before a run"
	step "move the full run's worktree to $short" git -C "$FULLRUN_WT" checkout --quiet --detach "$commit"
else
	step "make the full run's worktree" bash "$DESK_HERE/worktree.sh" "$FULLRUN_WT" desk "$commit"
fi

wave=main-$short
. "$DESK_HERE/env.sh" "$wave" "$FULLRUN_WT" desk || die "env.sh refused the full run's worktree"
dir=$(results_dir "$wave" fullrun)
echo "desk: full run of $short in $FULLRUN_WT; results in $dir"
# An increment of 39 reaches nice 19 from any start: ananicy puts every process named bash at nice -4, so `nice -n 19`
# from the desk's shell gave 15 or 19, depending on when it struck.
run_recorded "$dir" "$FULLRUN_WT" "desk-fullrun-$short-$$" "$FULLRUN_WEIGHT" nice -n 39 cargo xtask fullrun
st=$RUN_STATUS
echo "desk: full run of $short: exit $st; log and records in $dir"
exit "$st"

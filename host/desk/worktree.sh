#!/bin/bash
# A new worktree ready to build:  bash host/desk/worktree.sh <worktree> <lane> <commit> [<branch>]
# git worktree add (a new branch at <commit>, or detached without one), the lane in <worktree>/.lane, and the
# prebuilt untracked trees copied from the integration checkout (lib.sh PREBUILT_TREES), as every lane needs them.
set -euo pipefail
. "$(dirname "$0")/lib.sh"

[ $# -ge 3 ] && [ $# -le 4 ] || die "usage: bash host/desk/worktree.sh <worktree> <lane> <commit> [<branch>]"
wt=$1 lane=$2 commit=$3
[[ $lane =~ ^[a-z0-9]+$ ]] || die "the lane '$lane' is not lower-case letters and digits"
[ ! -e "$wt" ] || die "$wt exists already"
prebuilt_present
if [ $# -eq 4 ]; then
	step "add the worktree $wt on a new branch $4" git -C "$DESK_CHECKOUT" worktree add --quiet "$wt" -b "$4" "$commit"
else
	step "add the worktree $wt at $commit, detached" git -C "$DESK_CHECKOUT" worktree add --quiet --detach "$wt" "$commit"
fi
echo "$lane" >"$wt/.lane"
step "copy the prebuilt trees from $DESK_PREBUILT" copy_prebuilt "$wt"
echo "desk: worktree $wt ready (lane $lane)"

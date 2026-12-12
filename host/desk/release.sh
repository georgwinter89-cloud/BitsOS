#!/bin/bash
# A version for the update page, as the desk runs it (plan/guides/release.md section A), in two calls:
#   bash host/desk/release.sh dry <N> [notes]       fast-forward int/gp to main, then the dry run (release/dry-N.log)
#   bash host/desk/release.sh publish <N> [notes]   after reading the dry run: secret scan, --publish, the pushes
# The notes default to <desk>/release/wasistneu-N.txt (plain German, written by hand). Each step is printed before it
# runs; the first error stops everything after it. The secret scan is called where it lives (<desk>/
# desk-secret-scan.py) and is never copied into git: it may hold what it searches for. gh's login and the release
# key are Georg's; this script never reads the key.
set -euo pipefail
. "$(dirname "$0")/lib.sh"
desk_only

REL_WT=${DESK_RELEASE_CHECKOUT:-$DESK_BASE/int-gp}
REL_BRANCH=int/gp
REMOTE=werkstatt

[ $# -ge 2 ] && [ $# -le 3 ] || die "usage: bash host/desk/release.sh dry|publish <N> [notes]"
mode=$1 n=$2
[ "$mode" = dry ] || [ "$mode" = publish ] || die "the first word is dry or publish, not '$mode'"
[[ $n =~ ^[1-9][0-9]*$ ]] || die "the version '$n' is not a number"
notes=${3:-$DESK_DIR/release/wasistneu-$n.txt}
[ -f "$notes" ] || die "the notes $notes are missing (Was ist neu in Version $n, plain German)"
[ -d "$DESK_DIR/release" ] || die "the release folder $DESK_DIR/release is missing"
dry_log=$DESK_DIR/release/dry-$n.log
pub_log=$DESK_DIR/release/rel$n-publish.log

url=$(git -C "$REL_WT" config --get "remote.$REMOTE.url") || die "$REL_WT has no remote $REMOTE"
[[ $url =~ ^(https://github\.com/|git@github\.com:)([^/]+/[^/]+)$ ]] || die "the remote $REMOTE ($url) is not a GitHub repository"
repo=${BASH_REMATCH[2]%.git}

above_published() {
	local tags top
	tags=$(gh release list --repo "$repo" --limit 1000 --json tagName --jq '.[].tagName') || return 1
	top=$(sed -n 's/^version-\([0-9][0-9]*\)$/\1/p' <<<"$tags" | sort -n | tail -n1)
	echo "desk: highest published version in $repo: ${top:-none}"
	[ "$n" -gt "${top:-0}" ] || { echo "desk: $n is not above $top; a number is never reused"; return 1; }
}

clean_on_branch() {
	local b
	b=$(git -C "$REL_WT" branch --show-current)
	[ "$b" = "$REL_BRANCH" ] || { echo "desk: $REL_WT is on '$b', not $REL_BRANCH"; return 1; }
	local dirty
	dirty=$(git -C "$REL_WT" status --porcelain) || return 1
	[ -z "$dirty" ] || { echo "desk: $REL_WT has uncommitted changes"; return 1; }
}

# Not through env.sh: int-gp's .lane names the lane of its last wave, while a release has always built as lane gp.
release_env() {
	desk_run_env "$REL_WT" gp
	export V2_FW_EXTRA=gaming-pc V2_FW_STRICT=1
	cd "$REL_WT" || return 1
	echo "desk:   CARGO_TARGET_DIR=$CARGO_TARGET_DIR BITSOS_LANE=gp V2_FW_EXTRA=gaming-pc V2_FW_STRICT=1 V2_SYSROOT=$V2_SYSROOT; BITSOS_UPDATE_PUBKEY_FILE unset"
}

# logged <log> cmd...: the release's commit as the log's first line, then the command's output, also on screen.
logged() {
	local log=$1 st
	shift
	{
		echo "desk: release commit $(git -C "$REL_WT" rev-parse HEAD)"
		"$@"
	} 2>&1 | tee "$log"
	st=${PIPESTATUS[0]}
	return "$st"
}

# dry_matches: the dry run of this version verified its signature on the commit int/gp stands on now.
dry_matches() {
	[ -f "$dry_log" ] || { echo "desk: no dry run of version $n ($dry_log): run release.sh dry $n first and read it"; return 1; }
	grep -q "verified: version $n signed by" "$dry_log" || { echo "desk: $dry_log has no verified signature of version $n"; return 1; }
	local was now
	was=$(sed -n '1s/^desk: release commit //p' "$dry_log")
	now=$(git -C "$REL_WT" rev-parse HEAD)
	[ "$was" = "$now" ] || { echo "desk: the dry run was of ${was:-an unknown commit}, $REL_BRANCH is at $now: run the dry run again"; return 1; }
}

secret_scan() {
	local scan=$DESK_DIR/desk-secret-scan.py out
	[ -f "$scan" ] || { echo "desk: the secret scan $scan is missing"; return 1; }
	out=$(python3 -I "$scan") || { echo "$out"; echo "desk: the secret scan failed"; return 1; }
	echo "$out"
	grep -qE '^added lines [0-9]+ values [0-9]+ hits 0$' <<<"$out" || { echo "desk: the secret scan did not say hits 0: nothing is published or pushed"; return 1; }
}

step "check that $n is above every published version" above_published
echo "desk: note: $n must also be above every slot on both machines (system_list over MCP); the desk checks that itself"
step "check that $REL_WT is clean and on $REL_BRANCH" clean_on_branch

if [ "$mode" = dry ]; then
	step "fast-forward $REL_BRANCH to main" git -C "$REL_WT" merge --ff-only main
	step "the release environment (firmware of the Gaming-PC, strict)" release_env
	step "dry run of version $n into $dry_log" logged "$dry_log" cargo xtask update-release --version "$n" --notes "$notes" --release
	step "check that the dry run verified the signature" grep -q "verified: version $n signed by" "$dry_log"
	step "check that the dry run built a release kernel (DECISIONS 23.10.2026)" grep -q "^kernel: .*/kernel-release-plain$" "$dry_log"
	echo "desk: dry run of version $n done; read $dry_log, then: bash host/desk/release.sh publish $n"
	exit 0
fi

step "check that the dry run of $n is of this commit" dry_matches
step "check that $REL_BRANCH lies on main (the secret scan reads main)" git -C "$REL_WT" merge-base --is-ancestor "$REL_BRANCH" main
step "fetch $REMOTE (the scan's base is $REMOTE/main)" git -C "$DESK_CHECKOUT" fetch "$REMOTE"
step "secret scan of what main adds to $REMOTE/main" secret_scan
step "the release environment (firmware of the Gaming-PC, strict)" release_env
step "publish version $n into $pub_log" logged "$pub_log" cargo xtask update-release --version "$n" --notes "$notes" --release --publish
step "check that version $n is published" grep -q "version-$n published to" "$pub_log"
step "push $REL_BRANCH to $REMOTE" git -C "$REL_WT" push "$REMOTE" "$REL_BRANCH"
step "push $REL_BRANCH to $REMOTE as aktuell" git -C "$REL_WT" push "$REMOTE" "$REL_BRANCH:aktuell"
step "push main to $REMOTE" git -C "$REL_WT" push "$REMOTE" main
echo "desk: tell Georg: version $n is published to $repo from $(git -C "$REL_WT" rev-parse --short HEAD); $REL_BRANCH, aktuell and main are pushed to $REMOTE"

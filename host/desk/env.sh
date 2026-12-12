# The environment every desk run needs, for one worktree:  . host/desk/env.sh <wave> <worktree> <lane>
# Sourced, never run: it sets the caller's shell (target folder, lane, jobs, sysroot, DESK_WAVE for the results
# folder) and changes into the worktree. On a wrong argument it says why and changes nothing but defining its
# helpers (envlib.sh).

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
	echo "desk: env.sh must be sourced, not run: . ${BASH_SOURCE[0]} <wave> <worktree> <lane>" >&2
	exit 2
fi

. "$(dirname "${BASH_SOURCE[0]}")/envlib.sh"

desk_env() {
	local wave=$1 wt=$2 lane=$3 have
	if ! [[ $wave =~ ^[a-z0-9][a-z0-9-]*$ ]]; then
		echo "desk: env.sh: the wave '$wave' is not a name of lower-case letters, digits and dashes" >&2
		return 2
	fi
	if ! wt=$(cd "$wt" 2>/dev/null && pwd) || ! git -C "$wt" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
		echo "desk: env.sh: '$2' is not a git worktree" >&2
		return 2
	fi
	if [ ! -f "$wt/.lane" ]; then
		echo "desk: env.sh: $wt has no .lane file; write the lane there first (echo $lane > $wt/.lane)" >&2
		return 2
	fi
	have=$(head -n1 "$wt/.lane" | tr -d '[:space:]')
	if [ "${have,,}" != "${lane,,}" ]; then
		echo "desk: env.sh: $wt/.lane says '$have', not '$lane'" >&2
		return 2
	fi
	if [ ! -d "$DESK_SYSROOT" ]; then
		echo "desk: env.sh: the musl sysroot $DESK_SYSROOT is missing" >&2
		return 2
	fi
	desk_run_env "$wt" "$lane"
	export DESK_WAVE=$wave
	cd "$wt" || return 2
	echo "desk: env: wave $wave, worktree $wt, lane $lane, jobs $CARGO_BUILD_JOBS"
}

if [ $# -ne 3 ]; then
	echo "desk: usage: . host/desk/env.sh <wave> <worktree> <lane>" >&2
	(exit 2)
else
	desk_env "$@"
fi

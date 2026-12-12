# Sourced by every desk script: the shared places, the step printer, the check of env.sh's environment, the copy of
# the prebuilt trees and the recorded run in a systemd user scope. Paths are defaults the caller may override, so the
# host tests run every script against a temporary folder.

DESK_BASE=${DESK_BASE:-/var/tmp/claude-v2}
# gate.lock, fullrun.lock, release/, the secret scan (kept outside git: it may hold what it searches for).
DESK_DIR=${DESK_DIR:-$DESK_BASE/desk}
DESK_RESULTS=${DESK_RESULTS:-/daten/claude-v2/results}
# The integration checkout whose untracked prebuilt trees every new worktree copies.
DESK_PREBUILT=${DESK_PREBUILT:-$DESK_BASE/int-gp}
# Machine addresses and the MCP token's place: never in git (desk.env.example shows the keys).
DESK_CONFIG=${DESK_CONFIG:-$HOME/.config/bitsos-desk/desk.env}
DESK_HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# DESK_CHECKOUT (the desk's checkout, its sysroot) and the run environment.
. "$DESK_HERE/envlib.sh"

die() {
	echo "desk: $*" >&2
	exit 2
}

# The gate, the full run, a release and an install are the desk's alone (Georg 01.12., DO1-21): lane.js gives every
# wave agent BITSOS_AGENT, so a lane agent that reaches for one of them stops here instead of racing the desk.
desk_only() {
	[ -z "${BITSOS_AGENT:-}" ] || die "$(basename "$0") is the desk's alone; a wave agent ($BITSOS_AGENT) never runs it"
}

desk_step_n=0
# step "what" cmd...: prints the step and its command before it runs, stops the script on its first error.
step() {
	local what=$1
	shift
	desk_step_n=$((desk_step_n + 1))
	echo "desk: step $desk_step_n: $what"
	echo "desk:   \$$(printf ' %q' "$@")"
	local st=0
	"$@" || st=$?
	[ "$st" -eq 0 ] || die "step $desk_step_n ($what) failed with exit $st; nothing after it ran"
}

# need_env <worktree>: env.sh was sourced for this worktree.
need_env() {
	local wt=$1
	[ "${CARGO_TARGET_DIR:-}" = "$wt/target" ] || die "CARGO_TARGET_DIR is '${CARGO_TARGET_DIR:-}', not $wt/target: source host/desk/env.sh <wave> $wt <lane> first"
	[ -n "${BITSOS_LANE:-}" ] || die "BITSOS_LANE is not set: source host/desk/env.sh first"
	[ -n "${DESK_WAVE:-}" ] || die "DESK_WAVE is not set: source host/desk/env.sh first (it names the results folder)"
}

# results_dir <wave> <label>: a new folder for one run, <results>/<wave>/<label>, then -2, -3 for a repeated run.
results_dir() {
	local base=$DESK_RESULTS/$1/$2 d n=2
	d=$base
	while [ -e "$d" ]; do
		d=$base-$n
		n=$((n + 1))
	done
	mkdir -p "$d" || die "cannot make $d"
	echo "$d"
}

# The untracked trees a worktree needs before its first build (never pkg/cargo or pkg/cargo-gpu: their own cache).
PREBUILT_TREES=(
	user/sysroot/out
	user/ports/bubblewrap/build user/ports/bubblewrap/out
	user/ports/busybox/build user/ports/busybox/out
	user/ports/llama-cpp/build user/ports/llama-cpp/out
	user/ports/wine-wayland/out
	target/xtask/pkg/stick target/xtask/pkg/bin target/xtask/pkg/locale
)

prebuilt_present() {
	local t
	for t in "${PREBUILT_TREES[@]}"; do
		[ -e "$DESK_PREBUILT/$t" ] || die "the prebuilt tree $DESK_PREBUILT/$t is missing"
	done
}

copy_prebuilt() {
	local wt=$1 t
	prebuilt_present
	for t in "${PREBUILT_TREES[@]}"; do
		mkdir -p "$wt/$(dirname "$t")" && cp -a "$DESK_PREBUILT/$t" "$wt/$(dirname "$t")/" || die "cannot copy $t into $wt"
	done
}

# lock_holder <file>: who the lock file names (the desk scripts write their PID into it once they hold it).
lock_holder() {
	local p
	p=$(sed -n '1s/^\([0-9][0-9]*\)$/\1/p' "$1" 2>/dev/null)
	if [ -z "$p" ]; then
		echo "holder unknown"
	elif kill -0 "$p" 2>/dev/null; then
		echo "pid $p"
	else
		# The script is gone but the run's children (cargo, QEMU) inherited the lock and still hold the tests' ports.
		echo "pid $p, gone: children of its run still hold the lock; systemctl --user list-units 'desk-*' names their scope"
	fi
}

# lock_take <fd> <file>: holds the lock on that fd and names this script in the file. The fd is inherited by every
# child on purpose: a QEMU that outlives its script still holds the tests' ports, so it keeps the lock too.
lock_take() {
	local fd=$1 file=$2
	flock "$fd" || die "cannot take $file"
	echo "$$" >"$file"
}

# lock_must_be_free <file> <why>: stops the script while another holds that lock. Called with this script's own lock
# already held, so that of a gate and a full run starting at once, at least one sees the other.
lock_must_be_free() {
	local file=$1 why=$2 fd
	exec {fd}<>"$file"
	if ! flock -n "$fd"; then
		exec {fd}<&-
		die "$why ($file, $(lock_holder "$file"))"
	fi
	flock -u "$fd"
	exec {fd}<&-
}

# A run is refused below this much free space on its worktree's or its results' disk: a lane's target grew to 33 to
# 48 GB (measured on the wave 59 worktrees, 26.11.), and a disk that fills up midway fails tests as if the product
# were red.
FREE_FLOOR_GB=50

free_gb() {
	local gb
	gb=$(df -B1G --output=avail "$1" | tail -n1 | tr -d ' ') || die "df cannot read the free space of $1"
	[[ $gb =~ ^[0-9]+$ ]] || die "df said '$gb' for $1, not a number of GB"
	echo "$gb"
}

# need_free <path>...: each path's disk has FREE_FLOOR_GB free.
need_free() {
	local p gb
	for p in "$@"; do
		gb=$(free_gb "$p")
		[ "$gb" -ge "$FREE_FLOOR_GB" ] || die "only $gb GB free on the disk of $p, below $FREE_FLOOR_GB GB: free space first (host/desk/README.md names what can go)"
	done
}

# disk_state <worktree> <dir>: the free space of both disks, for run.txt.
disk_state() {
	local a b
	a=$(free_gb "$1") || return 2
	b=$(free_gb "$2") || return 2
	echo "free GB on the worktree's disk: $a, on the results' disk: $b"
}

# sizes <worktree> <dir>: the target folder and this run's results folder, for run.txt: neither is pruned by any
# script (README.md says what the desk deletes by hand).
sizes() {
	local t r
	if [ -d "$1/target" ]; then
		t=$(du -s -B1G "$1/target" | cut -f1) || die "du cannot measure $1/target"
		echo "target size: $t GB"
	else
		echo "target size: none (no $1/target)"
	fi
	r=$(du -s -B1M "$2" | cut -f1) || die "du cannot measure $2"
	echo "results folder size: $r MB"
}

host_state() {
	echo "loadavg: $(cut -d' ' -f1-3 /proc/loadavg)"
	echo "MemAvailable: $(awk '/^MemAvailable/{print $2, $3}' /proc/meminfo)"
	echo "qemu processes: $(pgrep -c -f qemu-system-x86_64 || true)"
	echo "cargo and rustc processes: $(pgrep -c -x 'cargo|rustc' || true)"
}

# run_recorded <dir> <worktree> <unit> <weight> cmd...: runs cmd in the worktree inside its own systemd user scope
# with that CPU and IO weight, the log in <dir>/run.log, the host's state and the result in <dir>/run.txt, then copies
# the logs and result records the run wrote. The command's exit status is left in RUN_STATUS; the function itself is
# called plainly, so that any failure of its own stops the script. TERM or INT stop the scope (cargo, QEMU and every
# other process of the run), and the record is still written.
run_recorded() {
	local dir=$1 wt=$2 unit=$3 weight=$4
	shift 4
	[ -n "${XDG_RUNTIME_DIR:-}" ] || die "XDG_RUNTIME_DIR is not set, so there is no user manager for systemd-run --user"
	command -v systemd-run >/dev/null || die "systemd-run is missing"
	need_free "$wt" "$dir"
	local run=$dir/run.txt start commit ni
	start=$(date +%s)
	commit=$(git -C "$wt" rev-parse HEAD)
	ni=$(awk '{print $19}' /proc/$$/stat)
	{
		echo "commit: $commit"
		echo "worktree: $wt"
		echo "command:$(printf ' %q' "$@")"
		echo "unit: $unit, CPUWeight $weight, IOWeight $weight"
		echo "nice of the caller: $ni"
		echo "nproc: $(nproc)"
		echo "start: $(date -d "@$start" -Is)"
		host_state | sed 's/^/start /'
		disk_state "$wt" "$dir" | sed 's/^/start /'
	} >"$run"
	# The caller's nice is inherited by the scope; the weight, not nice, is what this run sets.
	[ "$ni" -le 0 ] || echo "desk: note: this shell runs at nice $ni; the run inherits it (start the desk's shell at nice 0)"
	# In the background, because bash runs a trap only once its foreground command has ended: so TERM and INT reach
	# run_stop at once instead of after the whole run.
	desk_run_unit=$unit desk_stopped=0
	trap run_stop INT TERM
	(
		set +e
		cd "$wt" || exit 2
		systemd-run --user --scope --quiet --collect --unit="$unit" -p CPUWeight="$weight" -p IOWeight="$weight" -- "$@" 2>&1 | tee "$dir/run.log"
		exit "${PIPESTATUS[0]}"
	) &
	local pid=$!
	while :; do
		RUN_STATUS=0
		wait "$pid" || RUN_STATUS=$?
		kill -0 "$pid" 2>/dev/null || break
	done
	trap - INT TERM
	local end
	end=$(date +%s)
	copy_results "$wt" "$dir" "$start"
	{
		echo "end: $(date -d "@$end" -Is), $((end - start)) s"
		host_state | sed 's/^/end /'
		disk_state "$wt" "$dir" | sed 's/^/end /'
		sizes "$wt" "$dir" | sed 's/^/end /'
		[ "$desk_stopped" -eq 0 ] || echo "interrupted: the scope $unit was stopped"
		echo "exit: $RUN_STATUS"
		# A run that stops before its first step has no step line.
		grep '^xtask: step' "$dir/run.log" || true
	} >>"$run"
}

run_stop() {
	desk_stopped=1
	echo "desk: interrupted: stopping the scope $desk_run_unit (cargo, QEMU and every other process of the run)" >&2
	systemctl --user stop "$desk_run_unit.scope" || echo "desk: systemctl --user stop $desk_run_unit.scope failed: stop it by hand" >&2
}

# The result records of the test register (lane TR: one JSON line per test per run, <target>/xtask/results/).
RECORDS=xtask/results

# copy_new <from> <to> <find args...>: copies the files below <from> that find names, keeping their paths.
copy_new() {
	local from=$1 to=$2 list f
	shift 2
	list=$(cd "$from" && find "$@" -printf '%P\n') || die "cannot list the files in $from"
	while IFS= read -r f; do
		[ -n "$f" ] || continue
		mkdir -p "$to/$(dirname "$f")" && cp -p "$from/$f" "$to/$f" || die "cannot copy $from/$f into $to"
	done <<<"$list"
}

# copy_results <worktree> <dir> <start epoch>: the logs and records this run wrote, never the whole target folder
# (tens of GB) and never the files of earlier runs.
copy_results() {
	local t=$1/target dir=$2 since=$3
	if [ -d "$t/xtask" ]; then
		copy_new "$t/xtask" "$dir/logs" . -maxdepth 1 -name '*.log' -newermt "@$since"
	fi
	if [ -d "$t/xtask/runs" ]; then
		copy_new "$t/xtask/runs" "$dir/logs/runs" . -mindepth 2 -maxdepth 2 -name output.log -newermt "@$since"
	fi
	if [ -d "$t/$RECORDS" ]; then
		copy_new "$t/$RECORDS" "$dir/records" . -maxdepth 1 -name '*.jsonl' -newermt "@$since"
	fi
}

# desk_config KEY...: each key from the desk's machine file (KEY=value lines) into a shell variable of that name.
# The file stays outside git; a missing file or key stops the script with its name.
desk_config() {
	[ -f "$DESK_CONFIG" ] || die "the desk's machine file $DESK_CONFIG is missing (its keys: host/desk/desk.env.example)"
	local k v
	for k in "$@"; do
		v=$(sed -n "s/^$k=//p" "$DESK_CONFIG" | tail -n1)
		[ -n "$v" ] || die "$DESK_CONFIG has no $k= line (see host/desk/desk.env.example)"
		printf -v "$k" '%s' "$v"
	done
}

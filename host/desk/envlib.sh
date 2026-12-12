# Sourced by env.sh (into the desk's own shell) and by lib.sh (into every desk script): the checkout, its musl
# sysroot and the environment of a build or test run. It defines no exit and stops nothing, so sourcing it into an
# interactive shell is safe.

DESK_CHECKOUT=${DESK_CHECKOUT:-$HOME/BitsOS/V2}
DESK_SYSROOT=$DESK_CHECKOUT/user/sysroot/out/sysroot

# What must not leak from the desk's shell into a run: a display (programs would open windows), the update test key
# (an image would carry it in place of the release key) and another checkout's root.
desk_clean_env() {
	unset DISPLAY WAYLAND_DISPLAY BITSOS_UPDATE_PUBKEY_FILE BITSOS_ROOT
}

# desk_run_env <worktree> <lane>: the exports of a run in that worktree.
desk_run_env() {
	desk_clean_env
	export CARGO_TARGET_DIR=$1/target BITSOS_LANE=$2 CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-6} V2_SYSROOT=$DESK_SYSROOT
	# The compiler cache all lanes and the desk share (Georg 28.11.: sccache installed, 40 GB).
	export RUSTC_WRAPPER=sccache SCCACHE_DIR=/daten/claude-v2/sccache SCCACHE_CACHE_SIZE=40G CARGO_INCREMENTAL=0
}

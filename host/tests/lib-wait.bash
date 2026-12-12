# Sourced by scenarios whose QEMU waits end on progress, not on a budget (build rule 9): red once the serial log has
# not grown for QUIET_S (a hang), the ceiling only guards against a machine that keeps printing forever. Both are
# xtask ktest.rs's QUIET_S and DEFAULT_TIMEOUT_S, whose test holds this file and host/tests/cp/qmp_events.py (the
# same pair for Python) equal to them.
# shellcheck disable=SC2034 # unused here, read by the sourcing scripts
QUIET_S=180
CEILING_S=3600

# Until QEMU's QMP socket $1 exists, as long as the `cargo xtask qemu` wrapper $2 still runs (it syncs the images
# to the host's disk before QEMU starts, which takes as long as the disk needs): status 1 once the wrapper ended
# without it. No fixed time: the wrapper's own end is the bound.
wait_qmp_socket() {
    while [ ! -S "$1" ]; do
        kill -0 "$2" 2>/dev/null || [ -S "$1" ] || return 1
        sleep 0.1
    done
}

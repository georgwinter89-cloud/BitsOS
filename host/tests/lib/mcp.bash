# Sourced (after the scenario's `cd` to the repository) by every QEMU scenario that reaches its machine over MCP
# (wave 65, MA): bitsmcp with mutual TLS is the one way in. Not a scenario itself.
#
# mcp_image ARGS...   `cargo xtask image --test-pairing ARGS...`: the image carries this build tree's test key paired
#                     and confirmed and full access for it on /data (mcp=service; host/xtask/src/test_pairing.rs), so
#                     the scenario's first call works with nothing typed. Release paths refuse such an image.
# BITSOS_MCP_STORE    the key store of those images (target/xtask/mcp-test, made by the first mcp_image), exported:
#                     host/mcp/*.mjs take it as --tls auto, host/tests/lib/mcp_tls.py's Qemu connection as its store.
# BITSOS_MCP_STORE_UNGRANTED  the second key of those images (W65-1): paired, never confirmed, never granted; for
#                     what a client without full access may not do (mcp_tls.ungranted_store(), --tls on the mjs).
# mcp_grant_window IMG FIRST N   the same full-access grant into the pool on an NVMe image's window (N 512-byte
#                     blocks from FIRST) that the scenario's own boot made: /data lies there from then on and
#                     bitsinstall reads the grant from it. Run while no QEMU has the image open (host/testdata).
# mcp_keyboard_pair LOG QMP PORT STORE   W65-3: a machine without a lasting grant (no /data; a fresh stick whose
# mcp_keyboard_grant LOG QMP PORT STORE  data.img the kernel makes): pair the new store STORE and get full access
#                     (1 h) at the keyboard, as Georg does: the code from the console dialog on the serial log LOG,
#                     typed by QMP keys (console_dialog.bash) into a QEMU with the USB keyboard and -qmp on QMP.
#                     The image has no mcp_confirmer line (the test confirmer shows no dialog). The token: TOKEN.
#                     The grant lies on /data when there is one, else it holds until the next start only.
# The scenario's own checks are unchanged; the guest port stays mcp_port (bitsmcp serves there), the forward too.
# mcp/95-access keeps the real way (pairing and grant at the keyboard) with an image made without the flag.
# shellcheck shell=bash
BITSOS_MCP_STORE="$(pwd)/target/xtask/mcp-test"
export BITSOS_MCP_STORE
BITSOS_MCP_STORE_UNGRANTED="$BITSOS_MCP_STORE/ungranted"
export BITSOS_MCP_STORE_UNGRANTED
# shellcheck source=host/tests/lib/console_dialog.bash
. "$(dirname "${BASH_SOURCE[0]}")/console_dialog.bash"

mcp_image() {
    cargo xtask image --test-pairing "$@"
}

mcp_grant_window() {
    local client
    client="$(cat "$BITSOS_MCP_STORE/stick/confirmed")" || return 1
    cargo run -q -p testdata -- --into "$1" $(( $2 * 512 )) $(( $3 * 512 )) 512 "$client"
}

# Until bitsmcp and bitsinstall serve in serial log $1 (one boot's log).
mcp_wait_services() {
    wait_more "$1" "bitsmcp: serving MCP" 0 300 || { echo "RED: bitsmcp does not serve"; return 1; }
    wait_more "$1" "bitsinstall: serving installer requests" 0 120 || { echo "RED: bitsinstall does not serve"; return 1; }
}

mcp_keyboard_pair() {
    local log=$1 qmp=$2 port=$3 store=$4 fp asks bg
    mcp_wait_services "$log" || return 1
    fp="$(grep -ao "TLS server key sha256 [0-9a-f]\{64\}" "$log" | tail -1 | awk '{print $5}')"
    asks="$(grep -acF "tippe den Code" "$log" || true)"
    BITSOS_TOKEN="$TOKEN" node host/mcp/pair.mjs "127.0.0.1:$port" --store "$store" --expect "$fp" >"$store.pair.txt" 2>&1 &
    bg=$!
    if wait_more "$log" "tippe den Code" "$asks" 60; then
        # The dialog takes keys 2 s after it shows (bitsinstall's arming against keys typed before it).
        sleep 2.3
        qmp_typed "$qmp" "$(dialog_code "$log")"
    fi
    wait "$bg" || { echo "RED: pairing at the keyboard:"; cat "$store.pair.txt"; return 1; }
}

mcp_keyboard_grant() {
    local log=$1 qmp=$2 port=$3 store=$4 asks bg
    mcp_wait_services "$log" || return 1
    asks="$(grep -acF "tippe den Code" "$log" || true)"
    BITSOS_TOKEN="$TOKEN" node host/mcp/access.mjs "127.0.0.1:$port" request --hours 1 --tls "$store" >"$store.access.txt" 2>&1 &
    bg=$!
    if wait_more "$log" "tippe den Code" "$asks" 120; then
        qmp_typed "$qmp" 1
        sleep 2.3
        qmp_typed "$qmp" "$(dialog_code "$log")"
    fi
    wait "$bg" || { echo "RED: full access at the keyboard:"; cat "$store.access.txt"; return 1; }
}

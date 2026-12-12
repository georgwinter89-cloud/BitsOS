#!/bin/bash
# slow
# Wave 70 (FZ): fritzd, the FRITZ!Box service of the TV block (plan/spec/tv-block.md), on BitsOS in QEMU against a
# fake box. The whole run lives in a user and network namespace of its own (unshare -rn): only its loopback exists,
# so neither the guest nor anything here can reach Georg's LAN or his real box, and the box's fixed description
# port 49000 is this namespace's alone. QEMU's network is 192.168.178.1/24 with the host at 192.168.178.1, the
# fixed address fritzd asks (Georg 10.12.); that host is this loopback, where fritzd's example `fakebox` answers
# TR-064: the description on 49000, HTTPS with digest on
# LO+111 (UL's ports). fritz_check.py drives the guest over MCP: fritzd started by init as uid 1000, the settings
# set as root at the console (the password a secret only fritzd reads), block and free over the socket with
# `fritzd ask` and read back at the box, a timed free time of a few seconds ending in a block, and a timed free
# time ended by the block fritzd makes at SIGTERM when the guest powers off.
# proves: fritzd started by init reaches the box at 192.168.178.1 with its secret, blocks and frees the TV over its socket with the box's read-back, blocks when a timed free time ends and blocks at the shutdown's SIGTERM; red without any of them
# run: fullrun
# vcpus: 2
# mem: 2G
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/ul-90-fritz}"
LO="${BITSOS_PORT_LO:-28500}"
FWD=$((LO + 110))
TLS=$((LO + 111))
TOKEN="w70-fritz-token-8c1d"
NAME="${BITSOS_LANE:-UL}-fritz"
HERE="$(pwd)/host/tests/ul"
fail() { echo "RED: $*"; exit 1; }

if [ "${FRITZ_SCENARIO_NS:-}" != "1" ]; then
    for t in python3 openssl unshare ip; do command -v $t >/dev/null || fail "$t missing"; done
    rm -rf "$RUN_DIR"; mkdir -p "$RUN_DIR/box"
    RUN_DIR="$(realpath "$RUN_DIR")"
    # shellcheck source=host/tests/lib/mcp.bash
    . host/tests/lib/mcp.bash
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$RUN_DIR/box/key.pem" \
        -out "$RUN_DIR/box/cert.pem" -days 3650 -subj /CN=fritz.box > "$RUN_DIR/openssl.txt" 2>&1 \
        || fail "openssl made no certificate (see $RUN_DIR/openssl.txt)"
    cargo build -q --manifest-path user/Cargo.toml -p fritzd --example fakebox > "$RUN_DIR/fakebox-build.txt" 2>&1 \
        || fail "the fake box did not build (see $RUN_DIR/fakebox-build.txt)"
    mcp_image --name "$NAME" --config-extra "token=$TOKEN;mcp_port=8765;loglevel=info" > "$RUN_DIR/image.txt" 2>&1 \
        || fail "the image did not build (see $RUN_DIR/image.txt)"
    unshare -rn true 2>"$RUN_DIR/unshare.txt" || fail "no user and network namespace for the run (see $RUN_DIR/unshare.txt)"
    FRITZ_SCENARIO_NS=1 RUN_DIR="$RUN_DIR" BITSOS_MCP_STORE="$BITSOS_MCP_STORE" CARGO_NET_OFFLINE=true \
        exec unshare -rn bash "$HERE/90-fritz.sh" "$@"
fi

# Inside the namespace: its loopback is the only network.
ip link set lo up || fail "the namespace's loopback does not come up"
# shellcheck source=host/tests/mcp/lib.bash
. host/tests/mcp/lib.bash
FAKEBOX="${CARGO_TARGET_DIR:-user/target}/debug/examples/fakebox"
[ -x "$FAKEBOX" ] || fail "no fake box at $FAKEBOX"
LOG="$RUN_DIR/serial.log"
QMP="$RUN_DIR/qmp.sock"
BPID=""
QPID=""
cleanup() {
    if [ -n "$QPID" ]; then stop_run "$QPID" "$NAME"; fi
    if [ -n "$BPID" ]; then kill "$BPID" 2>/dev/null || true; wait "$BPID" 2>/dev/null || true; fi
}
trap cleanup EXIT
"$FAKEBOX" "$RUN_DIR/box" 127.0.0.1:49000 "127.0.0.1:$TLS" "$RUN_DIR/box/cert.pem" "$RUN_DIR/box/key.pem" \
    bitsos w70-geheim AA:BB:CC:00:11:22 192.168.100.30 > "$RUN_DIR/fakebox.txt" 2>&1 &
BPID=$!
for _ in $(seq 1 100); do [ -f "$RUN_DIR/box/ready" ] && break; sleep 0.1; done
[ -f "$RUN_DIR/box/ready" ] || { cat "$RUN_DIR/fakebox.txt"; fail "the fake box did not start"; }

stop_qemu "$NAME"
rm -f "$LOG" "$QMP"
cargo xtask qemu --name "$NAME" --net none --timeout 900 --serial-log "$LOG" -- \
    -netdev "user,id=n0,net=192.168.178.1/24,host=192.168.178.1,hostfwd=tcp:127.0.0.1:$FWD-:8765" -device virtio-net-pci,netdev=n0 \
    -machine i8042=off -device qemu-xhci,id=xb -device usb-kbd,bus=xb.0,port=1,id=kbd1 \
    -qmp "unix:$QMP,server=on,wait=off" > "$RUN_DIR/qemu.out" 2>&1 &
QPID=$!

python3 -I "$HERE/fritz_check.py" "$FWD" "$TOKEN" "$LOG" "$QMP" "$RUN_DIR/box/calls.log" || fail "the check failed"
for _ in $(seq 1 60); do kill -0 "$QPID" 2>/dev/null || break; sleep 1; done
kill -0 "$QPID" 2>/dev/null && fail "QEMU still runs after the power-off"
grep -aq "PANIC" "$LOG" && fail "a panic"
grep -aq "$TOKEN" "$LOG" && fail "the token appears in the log (R8i)"
# The password typed at the console shows on the console's mirror; fritzd's own lines must never carry it.
grep -a "fritzd " "$LOG" | grep -q "w70-geheim" && fail "fritzd's lines carry the box password"
grep -aq "fritzd shutdown.blocked" "$LOG" || fail "no event that fritzd blocked at SIGTERM"
last="$(grep -a "^DisallowWANAccessByIP" "$RUN_DIR/box/calls.log" | tail -1)"
[ "$last" = "DisallowWANAccessByIP 192.168.100.30 1" ] || fail "the box's last change is not the block (it is: $last)"
echo "ul fritz: green (fritzd by init, block and free read back, a timed free time ends blocked, SIGTERM blocks)"

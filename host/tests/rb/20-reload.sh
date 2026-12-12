#!/bin/bash
# slow
# RB-5a/RB-5b: Reload over MCP under QEMU (KVM) with an igb card (polled igc driver, slirp), qemu-xhci (the stick)
# and 16 CPUs (RB_SMP): refusals (ftp://, a public address), a dry run, ten reloads in a row (counter, TSC rate,
# CONFIG and a different initramfs each time; the old kernel stopped its 15 APs and sent them INIT, the new one
# starts all 16 CPUs again; MCP back each time, its time printed: the 20 s are judged on the Mini-PC), one reload under memory pressure (the new kernel gets
# all memory back) and one refused for lack of memory (the old kernel goes on). The bundles come from a host HTTP
# server in the RB port range (guest: http://10.0.2.2:<port>/<k>/KERNEL + INITRD). End lines are read from the
# serial log, the late ones (CONFIG, TSC re-check) from the new kernel's log over MCP (RB-fl).
# Ports: BITSOS_PORT_LO defaults to RB's range (23000); outside the suite another lane passes a port of its own
# range with BITSOS_LANE (e.g. BITSOS_LANE=desk BITSOS_PORT_LO=20000, BITSOS_LANE=mm BITSOS_PORT_LO=21800).
# proves: ten Reloads in a row over MCP each bring all 16 CPUs back with a new initramfs, refusals and a dry run change nothing, and a reload short of memory is refused
# run: gate
# vcpus: 16
# mem: 2G
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
. host/tests/lib-wait.bash
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/rb-20-reload}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
HERE="$(pwd)/host/tests/rb"
LO="${BITSOS_PORT_LO:-23000}"
MCP_FWD=$((LO + 100))
HTTP=$((LO + 110))
TOKEN="rb5a-scenario-token-91c2"
export RB18_PSK="rb18-fake-psk-not-real"
LOG="$RUN_DIR/serial.log"
NAME=rb-reload
SMP="${RB_SMP:-16}"

# Needs the desk's kernel lines (RB-5a's change request 1): without kexec::set_boot_info the
# kernel cannot hand its BootInfo on, without net::init MCP is not reachable from the host.
if ! grep -q "kexec::set_boot_info" kernel/src/main.rs || ! grep -q "net::init" kernel/src/main.rs; then
    echo "FAIL: kernel/src/main.rs lacks kexec::set_boot_info or net::init (desk change request 1 of RB-5a / NW-3)"
    exit 1
fi

# The MCP log parsing first (seconds, no QEMU); 15-reload-parser.sh runs the same in the plain gate.
python3 -I "$HERE/reload_scenario.py" --selftest > "$RUN_DIR/selftest.out" || { cat "$RUN_DIR/selftest.out"; exit 1; }

# INT-W27b (SX-3b/3c CR6): the squeeze leaves room for the test bundle's initramfs (~180 MB since the animation
# sets); since wave 66's repair (R-1) Reload stages it in single frames, no piece of its size is needed. The value
# stays (build rule 9); reload_scenario.py reads the same value.
export RB_SQUEEZE_MB=${RB_SQUEEZE_MB:-512}
# RB-18: a made-up passphrase (no WLAN card here): blanked in the boot record, named in the summary after each Reload.
# ktest_run: the zeroed-frame check around the first Reload (rb.reload.*) is of this run only, also by hand.
mcp_image --name "$NAME" --config-extra "ktest_run=rb/20-reload;token=$TOKEN;wlan_psk=$RB18_PSK;mcp_port=8765;loglevel=info;rb_squeeze_mb=$RB_SQUEEZE_MB;rb_choke_mb=10"
BUNDLES="$RUN_DIR/bundles"
rm -rf "$BUNDLES"
mkdir -p "$BUNDLES/base"
cp "target/xtask/esp-$NAME/BITSOS2/SYS/1/KERNEL" "target/xtask/esp-$NAME/BITSOS2/SYS/1/INITRD" "$BUNDLES/base/"

python3 -I -m http.server --bind 127.0.0.1 --directory "$BUNDLES" "$HTTP" > "$RUN_DIR/http.log" 2>&1 &
HPID=$!
rm -f "$LOG"
cargo xtask qemu --name "$NAME" --smp "$SMP" --net igb --hostfwd "$MCP_FWD:8765" --timeout "$CEILING_S" --quiet "$QUIET_S" --serial-log "$LOG" > "$RUN_DIR/qemu.out" 2>&1 &
QPID=$!
cleanup() {
    # xtask's own QEMU child goes with it; stop it by the PID xtask printed ("qemu pid N") if it outlived xtask.
    # Not by name: the name carries the lane (v2-<lane>-<name>), and a run under another lane left its QEMU
    # holding the forwarded port (desk, 20.10.).
    local qemu
    qemu=$(sed -n 's/^xtask: qemu pid \([0-9]*\).*/\1/p' "$RUN_DIR/qemu.out" 2>/dev/null | head -1)
    for p in "$QPID" "$HPID" $qemu; do
        if kill -0 "$p" 2>/dev/null; then kill "$p" 2>/dev/null || true; wait "$p" 2>/dev/null || true; fi
    done
}
trap cleanup EXIT

python3 -I "$HERE/reload_scenario.py" "$MCP_FWD" "$TOKEN" "$LOG" "$BUNDLES" "$HTTP" "$SMP"
grep -a "kexec \(handover\|reload\.\(jump\|refused\)\)" "$LOG" | tail -30

# RB-16: every jump left its crumbs (CPUs stopped, one per device, quiesced, the bus-master sweep) before it: the
# jump line names the last one and their number (the wire and keep stores themselves are checked by
# 60-reboot-park.sh and the rb.wdt.crumb ktest; QEMU has no FCH watchdog).
jumps=$(grep -ac 'kexec reload\.jump ' "$LOG" || true)
crumbed=$(grep -a 'kexec reload\.jump ' "$LOG" | grep -aE 'last_crumb="?reload_sweep' | sed -n 's/.*crumb_seq=\([0-9]*\).*/\1/p' | awk '$1 >= 4' | wc -l)
if [ "$jumps" -gt 0 ] && [ "$crumbed" -eq "$jumps" ]; then
    echo "ok   every Reload jump ($jumps) came after the crumbs of its stages (RB-16)"
else
    echo "FAIL Reload jumps $jumps, with the stage crumbs $crumbed (RB-16: reload.jump crumb_seq>=4 last_crumb=reload_sweep)"
    exit 1
fi

# R-6: a Reload leaves the watchdog chip running and hands on a note naming it; the next kernel serves it from its
# Subsys level (`watchdog early`). QEMU has no FCH: no kernel hands on a chip note (tag WDOG = 474f4457), none
# serves early, and every start that got as far finds the chip absent (the chip across a real jump: the Mini-PC).
early=$(grep -ac 'watchdog early ' "$LOG" || true)
noted=$(grep -a 'crash notes\.handed ' "$LOG" | grep -ac '474f4457' || true)
absent=$(grep -ac 'watchdog absent ' "$LOG" || true)
if [ "$early" -eq 0 ] && [ "$noted" -eq 0 ] && [ "$absent" -ge "$jumps" ]; then
    echo "ok   no chip note handed on and no early serve without a chip, $absent starts found it absent (R-6)"
else
    echo "FAIL R-6 without a chip: early serves $early, chip notes handed on $noted, starts that found it absent $absent of at least $jumps"
    exit 1
fi

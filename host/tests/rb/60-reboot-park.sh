#!/bin/bash
# slow
# time-limit: 1500
# RB-quiesce: reboot and power-off with busy work on 15 APs (QEMU -smp 16, KVM). The other CPUs are parked before
# the drivers' quiesce (hal::kexec_stub::park_for_shutdown, Reload's stop): the test device's Quiesce
# (kexec quiesce_ktests.rs) logs `rb quiesce.test cpu=0 others_ran=0 lock_ok=true` when it ran on CPU 0 while
# the workers stood still and their lock was free. Runs:
#  1. reboot   (ktest rb.quiesce.qemu_action, rb_quiesce_test=reboot): park, quiesce_all, acpi::power::reboot
#              (it sleeps between reset steps beside the parked CPUs) -> RESET guest-reset, a second kernel start;
#  2. poweroff (rb_quiesce_test=poweroff) -> SHUTDOWN guest-shutdown;
#  3. platform-reboot / 4. platform-poweroff: platform::power::reboot/poweroff (the console's commands);
#  5. MCP: ktest rb.quiesce.load_for_mcp starts the workers, then the MCP tool `reboot`.
# Runs 3-5 check the park as runs 1 and 2 do (crates/platform/src/power.rs, crates/mcp/src/tools/reboot.rs).
# RB-14: the storage stop before the park: runs 3 and 5 log `block shutdown.done why=<reboot|mcp-reboot> ...` with
# every disk and layer listed before the park line; whether it was quiet within its 5 s is the Mini-PC's
# (host/tests/minipc/reboot-quiet.sh, Georg 28.11.2026).
# RB-15: the shutdown order of klog::shutdown on the console (runs 3 and 5): the mirror paused before the storage
# stop, the storage step, the park, the quiesce step, then the drivers' quiesce and the reset; no step out of
# order. Run 5 also has the console mirror on (CONFIG mirror= to V1's console-listen.mjs, igb): the listener
# must get every shutdown line (mirror_paused, shutdown.done, cpus.parked, step=quiesce) and "mirror ended"
# before the second start's start line, i.e. the end datagram left the card before the reset.
# Ports: RB's range (BITSOS_PORT_LO, default 23000); MCP forward at LO+120, the mirror listener at LO+130.
# proves: reboot and power-off with 15 busy APs park them before the drivers' quiesce and the storage stop, in order, with every shutdown line out before the reset
# run: gate
# vcpus: 16
# mem: 2G
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
RUN="${BITSOS_RUN_DIR:-target/xtask/runs/rb-60-reboot-park}"
mkdir -p "$RUN"
RUN="$(realpath "$RUN")"
HERE="$(pwd)/host/tests/rb"
QMP_EVENTS="$(pwd)/host/tests/cp/qmp_events.py"
# A boot, its reset and the next boot end on progress, not on a budget (lib-wait.bash: the ktest boots' bound, which
# the same bitsboot loading the same debug kernel passes in every gate).
. host/tests/lib-wait.bash
LO="${BITSOS_PORT_LO:-23000}"
MCP_FWD=$((LO + 120))
MIRROR_PORT=$((LO + 130))
# V1's host listener, unchanged (BITSOS_LISTENER overrides where V1 lies; no home value in the public tree).
LISTENER="${BITSOS_LISTENER:-$HOME/BitsOS/BitsOS-Plattform/console-listen.mjs}"
command -v node > /dev/null || { echo "RED: node is not installed (console-listen.mjs needs it)"; exit 1; }
[ -f "$LISTENER" ] || { echo "RED: $LISTENER missing"; exit 1; }
TOKEN="rbq-scenario-token-5e7a"
SMP="${RB_SMP:-16}"
OTHERS=$((SMP - 1))
fail=0
check() { if grep -aEq -- "$2" "$1"; then echo "ok   $3"; else echo "FAIL $3 (no '$2' in $(basename "$1"))"; fail=1; fi; }
# order FILE A B WHAT: the first line matching A comes before the first line matching B.
order() {
    local a b
    a=$(grep -anE -- "$2" "$1" | head -1 | cut -d: -f1)
    b=$(grep -anE -- "$3" "$1" | head -1 | cut -d: -f1)
    if [ -n "$a" ] && [ -n "$b" ] && [ "$a" -lt "$b" ]; then echo "ok   $4"; else echo "FAIL $4 (line ${a:-none} of '$2', ${b:-none} of '$3')"; fail=1; fi
}

# storage_stop LOG WHY LABEL: RB-14's storage stop ran, listed every disk and layer it counted, and one that was not
# quiet says why. Whether it ended quiet within its 5 s is judged on the Mini-PC (Georg 28.11.2026:
# host/tests/minipc/reboot-quiet.sh); here it is only printed (W61 KR: the stick still busy at QEMU's device past
# the budget under the host's load).
storage_stop() {
    local w="why=\"?$2\"?" done disks layers
    done=$(grep -aoE "block shutdown\.done $w disks=[0-9]+ layers=[0-9]+ quiet=(true|false) ms=[0-9]+ budget_ms=[0-9]+" "$1" | head -1)
    if [ -z "$done" ]; then echo "FAIL $3: the storage stop's line (RB-14)"; fail=1; return; fi
    echo "ok   $3: the storage stop ran (RB-14)"
    disks=$(sed -E 's/.* disks=([0-9]+) .*/\1/' <<<"$done"); layers=$(sed -E 's/.* layers=([0-9]+) .*/\1/' <<<"$done")
    if [ "$(grep -acE "block shutdown\.disk $w " "$1")" = "$disks" ] && [ "$(grep -acE "block shutdown\.layer $w " "$1")" = "$layers" ]; then
        echo "ok   $3: every disk ($disks) and layer ($layers) of the stop listed (RB-14)"
    else
        echo "FAIL $3: $disks disk(s) and $layers layer(s) counted, not each listed (RB-14)"; fail=1
    fi
    if grep -aE "block shutdown\.layer $w .*idle=false" "$1" | grep -qE 'detail=(""|$| )'; then
        echo "FAIL $3: a layer that was not idle does not say why (RB-14)"; fail=1
    else
        echo "ok   $3: a disk or layer that was not quiet says why (RB-14)"
    fi
    echo "time: $3: $(grep -oE 'quiet=(true|false) ms=[0-9]+ budget_ms=[0-9]+' <<<"$done") (judged on the Mini-PC: host/tests/minipc/reboot-quiet.sh)"
}

PIDS=()
stop_run() { # qemu.out of the run, xtask pid
    local vm
    vm=$(grep -aoE 'qemu pid [0-9]+' "$1" 2>/dev/null | tail -1 | awk '{print $3}' || true)
    # Our own QEMU by the PID xtask printed, never by name.
    if [ -n "$vm" ] && kill -0 "$vm" 2>/dev/null; then kill "$vm" 2>/dev/null || true; fi
    if kill -0 "$2" 2>/dev/null; then kill "$2" 2>/dev/null || true; fi
    wait "$2" 2>/dev/null || true
}
cleanup() { for p in "${PIDS[@]}"; do kill -0 "$p" 2>/dev/null && kill "$p" 2>/dev/null; done; true; }
trap cleanup EXIT

run() { # tag, config extra, qmp helper args, extra qemu args...
    local tag="$1" cfg="$2" helper="$3"
    shift 3
    local name="rbq-$tag" sock="$RUN/$tag.qmp" log="$RUN/$tag.log"
    rm -f "$sock" "$log"
    cargo xtask image --name "$name" --ktest --config-extra "$cfg" > "$RUN/$tag-image.txt" 2>&1
    cargo xtask qemu --name "$name" --smp "$SMP" --timeout "$CEILING_S" --quiet "$QUIET_S" --boot-retries 4 --serial-log "$log" -- -qmp "unix:$sock,server,wait=off" "$@" > "$RUN/$tag-qemu.txt" 2>&1 &
    local qpid=$!
    PIDS+=("$qpid")
    # shellcheck disable=SC2086
    python3 -I "$QMP_EVENTS" "$sock" "$CEILING_S" --quiet "$QUIET_S" $helper --serial "$log" --quit > "$RUN/$tag-events.txt" 2>&1 || true
    for _ in $(seq 1 30); do kill -0 "$qpid" 2>/dev/null || break; sleep 1; done
    stop_run "$RUN/$tag-qemu.txt" "$qpid"
    touch "$log"
}

parked_lines() { # log, label
    check "$1" "rb quiesce\.test cpu=0 others_ran=0 lock_ok=true workers=$OTHERS" "$2: the test Quiesce ran on CPU 0 while the $OTHERS workers stood still, their lock free"
}

reset_lines() { # tag, label
    check "$RUN/$1-events.txt" '"event": "RESET".*"reason": "guest-reset"' "$2: QEMU saw a guest reset"
    local n
    n=$(grep -ac 'kernel start' "$RUN/$1.log" || true)
    if [ "${n:-0}" -ge 2 ]; then echo "ok   $2: the machine came back ($n kernel starts)"; else
        echo "FAIL $2: $n kernel start(s), wanted 2"; fail=1
        # What the second boot got to (W62 KR: no red log was kept): the firmware's lines after the last kernel line
        # (OVMF giving up on the stick, a bitsboot that stalled) and how the wait ended.
        echo "     after the reset: $(awk '/kernel start|power reboot\.requested/ { n = NR } END { print n + 0 }' "$RUN/$1.log" | xargs -I{} sed -n '{},$p' "$RUN/$1.log" | grep -aE 'BdsDxe|No bootable|bitsboot:' | tail -6 | tr '\n' '|')"
        echo "     the wait: $(grep -avE '^\{' "$RUN/$1-events.txt" | tail -3 | tr '\n' '|') $(grep -a 'xtask: ' "$RUN/$1-qemu.txt" | tail -3 | tr '\n' '|')"
    fi
}

off_lines() { # tag, label
    check "$RUN/$1-events.txt" '"event": "SHUTDOWN".*"reason": "guest-shutdown"' "$2: QEMU saw the guest switch itself off"
    if grep -aq "KTEST FAIL rb.quiesce.qemu_action" "$RUN/$1.log"; then echo "FAIL $2: power-off came back"; fail=1; fi
}

KT="ktest=rb.quiesce.qemu_action"

run reboot "$KT;rb_quiesce_test=reboot" "--resets 1 --boots 2" -action reboot=reset
check "$RUN/reboot.log" "rb cpus\.parked what=\"?reboot\"? cpus_stopped=$OTHERS by_irq=$OTHERS " "reboot: every AP parked by the park IPI"
check "$RUN/reboot.log" "rb quiesce\.all devices=.*rb-quiesce-test" "reboot: quiesce_all after the park"
parked_lines "$RUN/reboot.log" "reboot"
check "$RUN/reboot.log" 'power reboot\.step n=1 ' "reboot: the reset sequence ran with the CPUs parked"
reset_lines reboot "reboot"

run off "$KT;rb_quiesce_test=poweroff" "--until-shutdown" -action shutdown=pause
check "$RUN/off.log" "rb cpus\.parked what=\"?poweroff\"? cpus_stopped=$OTHERS by_irq=$OTHERS " "poweroff: every AP parked by the park IPI"
parked_lines "$RUN/off.log" "poweroff"
check "$RUN/off.log" 'power off\.slp_typ ' "poweroff: SLP_TYP written with the CPUs parked"
off_lines off "poweroff"

run preboot "$KT;rb_quiesce_test=platform-reboot" "--resets 1 --boots 2" -action reboot=reset
reset_lines preboot "platform reboot"
run poff "$KT;rb_quiesce_test=platform-poweroff" "--until-shutdown" -action shutdown=pause
off_lines poff "platform poweroff"
check "$RUN/preboot.log" "power cpus\.parked what=\"?reboot\"? cpus_stopped=$OTHERS by_irq=$OTHERS" "platform reboot: parked first"
parked_lines "$RUN/preboot.log" "platform reboot"
check "$RUN/poff.log" "power cpus\.parked what=\"?poweroff\"? cpus_stopped=$OTHERS by_irq=$OTHERS" "platform poweroff: parked first"
parked_lines "$RUN/poff.log" "platform poweroff"
storage_stop "$RUN/preboot.log" reboot "platform reboot"
order "$RUN/preboot.log" 'block shutdown\.done why="?reboot"? ' 'power cpus\.parked what="?reboot"? ' "platform reboot: storage stop before the park (RB-14)"

# shutdown_order LOG WHAT LABEL STOP_LINE: RB-15's order of klog::shutdown on the console.
shutdown_order() {
    local w="what=\"?$2\"?"
    order "$1" "shutdown mirror_paused $w" "block shutdown\.done why=\"?$2\"? " "$3: mirror paused before the storage stop (RB-15)"
    order "$1" "block shutdown\.done why=\"?$2\"? " "shutdown step $w step=\"?storage" "$3: storage step after the storage stop (RB-15)"
    order "$1" "shutdown step $w step=\"?storage" "power cpus\.parked $w " "$3: park after the storage step (RB-15)"
    order "$1" "power cpus\.parked $w " "shutdown step $w step=\"?parked" "$3: parked step after the park (RB-15)"
    order "$1" "shutdown step $w step=\"?parked" "shutdown step $w step=\"?quiesce" "$3: quiesce step after the parked step (RB-15)"
    order "$1" "shutdown step $w step=\"?quiesce" "$4" "$3: the drivers' quiesce after the quiesce step (RB-15)"
    order "$1" "$4" "shutdown step $w step=\"?reset" "$3: the reset step last (RB-15)"
    if grep -aEq "shutdown step $w .*in_order=false" "$1"; then echo "FAIL $3: a shutdown step out of order"; fail=1; else echo "ok   $3: no step out of order"; fi
}
shutdown_order "$RUN/preboot.log" reboot "platform reboot" 'power reboot\.requested '

# 5. MCP reboot with load on the APs (a normal image, not a ktest image), the console mirror on.
tag=mcp
log="$RUN/$tag.log"
sock="$RUN/$tag.qmp"
rm -f "$log" "$sock"
listen_out="$RUN/$tag-listener.txt"
rm -f "$listen_out"
node "$LISTENER" "$MIRROR_PORT" "$listen_out" > "$listen_out.out" 2>&1 &
lpid=$!
PIDS+=("$lpid")
for _ in $(seq 50); do grep -q "listening on UDP port $MIRROR_PORT" "$listen_out" 2> /dev/null && break; sleep 0.1; done
mirror_cfg=";mirror=10.0.2.2:$MIRROR_PORT"
mcp_image --name rbq-mcp --config-extra "token=$TOKEN;mcp_port=8765;loglevel=info;rb_quiesce_load_s=120$mirror_cfg" > "$RUN/$tag-image.txt" 2>&1
cargo xtask qemu --name rbq-mcp --smp "$SMP" --net igb --hostfwd "$MCP_FWD:8765" --timeout "$CEILING_S" --quiet "$QUIET_S" --serial-log "$log" -- -qmp "unix:$sock,server,wait=off" -action reboot=reset > "$RUN/$tag-qemu.txt" 2>&1 &
qpid=$!
PIDS+=("$qpid")
python3 -I "$QMP_EVENTS" "$sock" "$CEILING_S" --quiet "$QUIET_S" --resets 1 --boots 2 --serial "$log" --quit > "$RUN/$tag-events.txt" 2>&1 &
epid=$!
PIDS+=("$epid")
python3 -I "$HERE/mcp_reboot.py" "$MCP_FWD" "$TOKEN" > "$RUN/$tag-driver.txt" 2>&1 || { echo "FAIL MCP driver:"; cat "$RUN/$tag-driver.txt"; fail=1; }
cat "$RUN/$tag-driver.txt"
wait "$epid" 2>/dev/null || true
stop_run "$RUN/$tag-qemu.txt" "$qpid"
touch "$log"
reset_lines mcp "MCP reboot"
check "$log" "rb quiesce\.load workers=$OTHERS seconds=120" "MCP reboot: busy workers on every AP"
check "$log" "rb quiesce\.test cpu=[0-9]+ .*lock_ok=true workers=$OTHERS" "MCP reboot: the test Quiesce ran in quiesce_all"
check "$log" "power cpus\.parked what=\"?mcp-reboot\"? cpus_stopped=$OTHERS by_irq=$OTHERS" "MCP reboot: parked first"
parked_lines "$log" "MCP reboot"
storage_stop "$log" mcp-reboot "MCP reboot"
check "$log" 'mcp reboot\.(synced|sync_timeout|sync_skipped) .*ms=[0-9]+' "MCP reboot: the write-back's time is logged (RB-14)"
order "$log" 'block shutdown\.done why="?mcp-reboot"? ' 'power cpus\.parked what="?mcp-reboot"? ' "MCP reboot: storage stop before the park (RB-14)"
shutdown_order "$log" mcp-reboot "MCP reboot" 'mcp reboot\.quiesced '
check "$log" 'shutdown mirror_paused what="?mcp-reboot"? .*done=true' "MCP reboot: the mirror paused, the card said its raw frames were sent (RB-15)"
check "$log" 'mcp reboot\.quiesced devices="?([^ ]*,)?mirror,([^ ]*,)?igc0' "MCP reboot: the mirror quiesced before the card (RB-15)"
sleep 1
kill -INT "$lpid" 2> /dev/null || true
wait "$lpid" 2> /dev/null || true
for l in 'shutdown mirror_paused what="?mcp-reboot"?' 'block shutdown\.done why="?mcp-reboot"? ' 'power cpus\.parked what="?mcp-reboot"? ' 'shutdown step what="?mcp-reboot"? step="?quiesce'; do
    check "$listen_out" "$l" "MCP reboot listener: '$l' arrived (RB-15, raw path)"
done
order "$listen_out" 'shutdown step what="?mcp-reboot"? step="?quiesce' 'mirror ended' "MCP reboot listener: the quiesce step before the end datagram (RB-15)"
# The end datagram goes out in the quiesce, before the reset; the second kernel's mirror start (if it went
# live before QEMU was stopped) comes after it.
ended=$(grep -an 'mirror ended' "$listen_out" | head -1 | cut -d: -f1)
second=$(grep -anE ' start [0-9]+: ' "$listen_out" | sed -n 2p | cut -d: -f1)
if [ -n "$ended" ] && { [ -z "$second" ] || [ "$ended" -lt "$second" ]; }; then
    echo "ok   MCP reboot listener: 'mirror ended' (line $ended) before the reset${second:+ and the second start (line $second)} (RB-15)"
else
    echo "FAIL MCP reboot listener: 'mirror ended' line ${ended:-none}, second start line ${second:-none} (RB-15)"; fail=1
fi
if grep -aq 'bytes lost\]' "$listen_out"; then echo "FAIL MCP reboot listener: a loss marker"; fail=1; else echo "ok   MCP reboot listener: nothing lost"; fi
# RB-16: a breadcrumb before each step and each device's quiesce on the wire (the mirror and its card
# quiesced after every other device); the card's own crumb under the crumb stream after the end datagram.
check "$listen_out" 'crumb [0-9]+ quiesce "?mcp-reboot' "MCP reboot listener: the quiesce step's breadcrumb (RB-16)"
order "$listen_out" 'crumb [0-9]+ device rb-quiesce-test' 'crumb [0-9]+ device mirror' "MCP reboot listener: the test device's breadcrumb before the mirror's (RB-16)"
order "$listen_out" 'crumb [0-9]+ device mirror' 'mirror ended' "MCP reboot listener: the mirror's breadcrumb before its end datagram (RB-16)"
order "$listen_out" 'mirror ended' 'crumb [0-9]+ device igc0' "MCP reboot listener: the card's breadcrumb after the end, quiesced last (RB-16)"
check "$log" 'mcp reboot\.quiesced devices="?([^ ]*,)?rb-quiesce-test,([^ ]*,)?mirror,igc0"?([[:space:]]|$)' "MCP reboot: the transport (mirror, igc0) quiesced last (RB-16)"
# RB-17 CR-2: acpi::power::reboot leaves a crumb right before each reset write (FADT, CF9 6, CF9 0xE, 8042).
# QEMU cannot show those crumbs: the wire (mirror, card) is quiesced before the reset and QEMU has no FCH
# watchdog to keep them; CR-2's host test checks the mapping, the Mini-PC list (RB-17 K4) the next start's
# reading. Here only the source glue.
if grep -Eq 'klog::crumb::leave\(' crates/acpi/src/power.rs && grep -q 'fn crumb' crates/acpi/src/power.rs; then
    echo "ok   reboot: a crumb before each reset write in acpi::power::reboot (RB-17 CR-2)"
else
    echo "FAIL reboot: crates/acpi/src/power.rs leaves no crumb before its reset writes (RB-17 CR-2)"; fail=1
fi
# TS-1: this test ends the boot (or answers over MCP), so it prints no `KTEST ok` on the serial line: the ledger reads it here.
[ "$fail" != 0 ] || printf 'KTEST ok rb.quiesce.qemu_action (checked by this script)\nKTEST ok rb.quiesce.load_for_mcp (checked by this script)\n' >> "$RUN/ledger.txt"
exit $fail

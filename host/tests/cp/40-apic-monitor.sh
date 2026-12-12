#!/bin/bash
# CP-3: V1's apic-test.mjs monitor idea. A normal boot (no ktest) with a QMP socket; once the kernel says
# `irq enabled` and `kernel ready`, QEMU's HMP `info lapic` and `info pic` are compared with the MADT and the
# kernel's `irq route` events (apic_check.py): every routed pin (SCI, PS/2) with the MADT's trigger/polarity,
# its vector and the BSP as destination, masked until an owner installs a handler; every other pin masked,
# SVR 0x1FF, LINT0 masked, NMI on LINT1, LVT timer on its vector, no vector in service in all three samples
# (a second apart, so one long handler cannot be in all three; apic_isr_cases.py checks that judgement first),
# both 8259s masked at 0x20/0x28.
# proves: QEMU's own LAPIC and 8259 state after boot matches the MADT and the kernel's routed pins (trigger, polarity, vector, masks)
# run: gate
# vcpus: 2
# mem: 2G
set -eu
cd "$BITSOS_ROOT"
RUN="$BITSOS_RUN_DIR"
NAME="$BITSOS_LANE-apicmon"
python3 -I host/tests/cp/apic_isr_cases.py
log="$RUN/serial.log"
sock="$RUN/qmp.sock"
cargo xtask image --name "$NAME"
cargo xtask qemu --name "$NAME" --timeout 120 --serial-log "$log" -- -qmp "unix:$sock,server,nowait" > "$RUN/qemu.out" 2>&1 &
qpid=$!
up=no
for _ in $(seq 1 100); do
    if grep -aq 'irq enabled' "$log" 2>/dev/null && grep -aq 'kernel ready' "$log" 2>/dev/null && [ -S "$sock" ]; then up=yes; break; fi
    sleep 1
done
if [ "$up" = yes ]; then
    python3 -I host/tests/cp/qmp_hmp.py "$sock" 'info lapic' 'info pic' > "$RUN/monitor.txt" 2>&1 || true
    sleep 1
    python3 -I host/tests/cp/qmp_hmp.py "$sock" 'info lapic' >> "$RUN/monitor.txt" 2>&1 || true
    sleep 1
    python3 -I host/tests/cp/qmp_hmp.py "$sock" 'info lapic' --quit >> "$RUN/monitor.txt" 2>&1 || true
fi
# xtask ends with QEMU (or at its own timeout); our own PID only.
for _ in $(seq 1 30); do kill -0 "$qpid" 2>/dev/null || break; sleep 1; done
if kill -0 "$qpid" 2>/dev/null; then kill "$qpid" 2>/dev/null || true; fi
wait "$qpid" 2>/dev/null || true
if [ "$up" != yes ]; then
    echo "FAIL the kernel did not reach 'irq enabled' + 'kernel ready' within 100 s"
    tail -20 "$log" 2>/dev/null || true
    exit 1
fi
cat "$RUN/monitor.txt"
python3 -I host/tests/cp/apic_check.py "$log" "$RUN/monitor.txt"

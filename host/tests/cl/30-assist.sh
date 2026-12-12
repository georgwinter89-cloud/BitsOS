#!/bin/bash
# slow
# CL-3a on V2 (QEMU): the native assistant client `assist` (in the image, run as uid 1000 through MCP `run`)
# against a fake AI provider on the host (assist_fake_api.py: all three protocols from recorded answers; no real
# provider is contacted). Wave 64 lets only the desktop's page KI change the AI's settings (`ai.*`), also for root
# and full access, so the scenario starts the guest once per state (W65-9): before each start it writes that
# state's prepared settings/ai.toml and the migration marker onto the image (assist_state.py), QEMU stopped.
# The starts: the image as built (the defaults, no provider: assist explains and contacts nobody); Fragt vorher
# (every change of an ai.* key refused for uid 1000, --confirm, `assist --add/--key` and MCP's full access; a
# text answer and `assist --test` from each provider kind; the machine's version through the kernel's local tools
# socket (CL-T); `assist --mcp`; a change asked and refused for want of anybody to ask; the key closed to other
# programs and to an assistant in a namespace of its own; `assist serve` (CL-3s)); Automodus (the model's
# settings_set and settings_undo run); Nur antworten (only the reading tools are offered); Nur lokal with the
# helper of version 2 as the fallback at each level (CL-6: the bell, its own tools under the one level); a helper
# of kind program that answers and one that hangs, ended at ai.timeout_s, with Gemini as the fallback; Nur lokal
# with the local network engine as the fallback (an openai_compatible chat), and without any fallback.
# Ports: lane range + 40 (MCP forward), + 42 (fake provider).
# proves: the assistant on V2 answers from every provider kind, runs tools only as the one AI level allows, nobody but the page KI changes the AI's settings (not uid 1000, not with --confirm, not MCP's full access; root's refusal is cl/20-settingsd-qemu's), and no key shows anywhere
# run: fullrun
# vcpus: 2
# mem: 2G
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
ROOT="$(pwd)"
for t in python3 mtype mcopy mdir mmd; do command -v $t >/dev/null || { echo "RED: $t missing"; exit 1; }; done
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/cl-30-assist}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
LO="${BITSOS_PORT_LO:-30000}"
FWD=$((LO + 40))
FAKE=$((LO + 42))
TOKEN="cl3a-scenario-token-5e7a"
KEY="sk-fake-qemu-8a2f-not-a-real-key"
NAME=cl-assist
IMG="target/xtask/$NAME.img"
# The prepared files hold the fake key: they do not stay in the run directory.
PREP="$RUN_DIR/prepared"
STARTS="$(python3 -I host/tests/cl/assist_state.py --list)"
[ -n "$STARTS" ] || { echo "RED: assist_state.py named no starts"; exit 1; }
rm -f "$RUN_DIR"/fake.log "$RUN_DIR"/serial-*.log

FPID=""
QPID=""
halt() {
    [ -n "$QPID" ] && kill "$QPID" 2>/dev/null || true
    pf="target/xtask/qemu-$NAME.pid"
    if [ -f "$pf" ]; then
        pid="$(head -1 "$pf")"
        if tr '\0' ' ' 2>/dev/null < "/proc/$pid/cmdline" | grep -Eq -- "-name v2-[A-Za-z0-9]+-$NAME( |$)"; then
            kill "$pid" 2>/dev/null || true
            # The next start writes the image: QEMU must have let go of it.
            for _ in $(seq 300); do [ -d "/proc/$pid" ] || break; sleep 0.1; done
            [ -d "/proc/$pid" ] && { echo "RED: QEMU $pid did not end after SIGTERM"; exit 1; }
        fi
    fi
    [ -n "$QPID" ] && wait "$QPID" 2>/dev/null || true
    QPID=""
}
stop() {
    halt
    [ -n "$FPID" ] && kill "$FPID" 2>/dev/null || true
    rm -rf "$PREP" "$RUN_DIR/ai.toml"
}
trap stop EXIT

python3 -I host/tests/cl/assist_fake_api.py "$FAKE" "$KEY" "$RUN_DIR/fake.log" > "$RUN_DIR/fake.out" 2>&1 &
FPID=$!
for _ in $(seq 50); do grep -q "fake AI provider" "$RUN_DIR/fake.out" 2>/dev/null && break; sleep 0.1; done
grep -q "fake AI provider" "$RUN_DIR/fake.out" || { cat "$RUN_DIR/fake.out"; echo "RED: the fake provider did not start (port $FAKE busy?)"; exit 1; }

# The image holds the user workspace's programs, assist among them (static musl, /bin/assist).
mcp_image --name "$NAME" --config-extra "token=$TOKEN;mcp_port=8765;loglevel=info;nvme_write=off"

for start in $STARTS; do
    if [ "$start" != fresh ]; then
        python3 -I host/tests/cl/assist_state.py "$start" "$FAKE" "$KEY" "$PREP"
        mdir -i "$IMG" ::BITSOS2/settings > /dev/null 2>&1 || mmd -i "$IMG" ::BITSOS2/settings
        mcopy -o -i "$IMG" "$PREP/ai.toml" "$PREP/MIGRATED" ::BITSOS2/settings/
    fi
    LOG="$RUN_DIR/serial-$start.log"
    cargo xtask qemu --name "$NAME" --net virtio --hostfwd "$FWD:8765" --timeout 600 --serial-log "$LOG" > "$RUN_DIR/qemu-$start.out" 2>&1 &
    QPID=$!
    python3 -I host/tests/cl/assist_qemu_check.py "$start" "$FWD" "$TOKEN" "$FAKE" "$KEY" "$RUN_DIR/fake.log" "$RUN_DIR"
    halt
    if grep -aq "PANIC" "$LOG"; then echo "RED: [$start] the kernel panicked"; tail -20 "$LOG"; exit 1; fi
    if grep -aqF "$KEY" "$LOG"; then echo "RED: [$start] the key is in the kernel log"; grep -aF "$KEY" "$LOG" | cut -c1-200 | head -3; exit 1; fi
    [ "$start" = ask ] || continue
    # Every removal was refused: g1 and its key are still in settingsd's file after the start.
    mtype -i "$IMG" ::BITSOS2/settings/ai.toml > "$RUN_DIR/ai.toml" 2>&1 || { cat "$RUN_DIR/ai.toml"; echo "RED: no ai.toml on the image"; exit 1; }
    grep -q '^ai.providers = "a1, o1, g1, ' "$RUN_DIR/ai.toml" && grep -q '^ai.provider.g1.kind = "gemini"' "$RUN_DIR/ai.toml" && grep -qF "ai.provider.g1.key = \"$KEY\"" "$RUN_DIR/ai.toml" \
        || { echo "RED: provider g1 or its key left ai.toml"; rm -f "$RUN_DIR/ai.toml"; exit 1; }
    rm -f "$RUN_DIR/ai.toml"
    echo "ok: the provider whose removal was refused is still in ai.toml with its key"
done
echo "ok: the key is in no start's kernel log, and no start panicked"

LOG="$RUN_DIR/serial-ask.log"
# CL-T: the kernel wrote the assistant's call down, and never turned the assistant away.
grep -aq "mcp local.call .*uid=1000 tool=version outcome=done" "$LOG" \
    || { echo "RED: no local.call event for the assistant's version call"; grep -a "mcp local\." "$LOG" | tail -5; exit 1; }
# The run provokes two refusals on purpose (an assistant in a namespace of its own, another program); any
# other reason means the door turned the real assistant away.
if grep -a "mcp local.refused" "$LOG" | grep -v "namespace of its own" | grep -vq "does not run the boot's /bin/assist"; then echo "RED: the local tools socket refused the assistant"; grep -a "mcp local.refused" "$LOG" | tail -3; exit 1; fi
echo "ok: the kernel logged the assistant's call of version at the local tools socket"
# Wave 64: each refused change of the AI's settings is written down with the program the kernel named.
for what in "set key=ai.level" "reset key=ai.level" "set key=ai.providers" "reset key=ai.provider.g1.key" "set key=ai.provider.a1.address"; do
    grep -aq "settingsd change.refused what=$what .*uid=1000 exe=/bin/settings by=kernel" "$LOG" \
        || { echo "RED: no change.refused event for $what from a command line of uid 1000"; grep -a "settingsd change" "$LOG" | tail -5; exit 1; }
done
echo "ok: the refused changes of the AI's settings are in the log with uid and program"
# CL-S, INT-CL3T: the refused request is written down with the program the kernel's record of connect named;
# the assistant in a namespace of its own was turned away at both doors, by name.
grep -aq "owner.refused what=get key=ai.provider.a1.key owner=assist .*uid=1000 exe=/bin/settings by=kernel" "$LOG" \
    || { echo "RED: no owner.refused event (by=kernel) for the stranger's request"; grep -a "settingsd" "$LOG" | tail -5; exit 1; }
grep -aq "peer.unknown what=get key=ai.provider.a1.key owner=assist .*exe=- by=kernel" "$LOG" \
    || { echo "RED: no peer.unknown event for the assistant in a namespace of its own"; grep -a "settingsd peer\." "$LOG" | tail -5; exit 1; }
grep -a "mcp local.refused" "$LOG" | grep -q "runs /bin/assist in a user or mount namespace of its own" \
    || { echo "RED: the local tools socket did not turn the assistant in a namespace away by name"; grep -a "mcp local\." "$LOG" | tail -5; exit 1; }
echo "ok: the kernel's record names who asks; a namespace's assistant gets neither key nor tools"
trap - EXIT
stop
# On the stick the key sits in settingsd's file for the ai keys and nowhere else: not in the journal.
mtype -i "$IMG" ::BITSOS2/settings/journal.log > "$RUN_DIR/journal.log" 2>&1 || { cat "$RUN_DIR/journal.log"; echo "RED: no journal on the image"; exit 1; }
if grep -qF "$KEY" "$RUN_DIR/journal.log"; then echo "RED: the key is in settingsd's journal"; exit 1; fi
grep -q '"key":"theme.scale"' "$RUN_DIR/journal.log" || { echo "RED: the journal does not have the model's changes of theme.scale"; exit 1; }
echo "ok: the journal has the starts' changes, without the key"
echo "assist on V2 (QEMU) against the fake provider: green"

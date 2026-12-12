#!/bin/bash
# slow
# PM-3: permd's rules per program against the real kernel under QEMU (a USB keyboard through QMP: QEMU has no
# desktop, Georg 18.11., so the text console asks as bitscomp's dialog would; the dialog itself is bitscomp's host
# test perm_app::tests). A test package `pmprobe` (a shell script, built here with the host's bitspkg) is installed
# into /apps as root (scripts typed into the root console) and started from the shell, so its process carries the
# package's ProgramId (exec rule, crates/proc program_id.rs). pm_permd_check.py checks, its docstring says each step:
#   install: permd registers perm.pmprobe.* and hands the rules to the kernel; the default asks for the microphone;
#   ask: opening the microphone asks „Pmprobe möchte auf das Mikrofon zugreifen“ on the console; the code injected
#     by MCP send_keys answers nothing; the USB keyboard's 2 (immer) and the code allow it and keep
#     perm.pmprobe.microphone = allow in settingsd (journal); the next open is not asked;
#   round trip: root's `settings undo` takes the answer back, the next open asks again, a real Esc refuses it;
#   rules: root sets perm.pmprobe.rules (deny a path and the audio device): the package is refused both, BitsOS's
#     own program the same path not;
#   removal: `bitspkg remove pmprobe` takes keys and rules along (settings and the MCP tool `permissions`).
# proves: a program's microphone question is answered only by the real keyboard, its answer is kept and undone as a setting, a permd rule denies a path and a device, and removal leaves no rule
# run: fullrun
# vcpus: 2
# mem: 2G
set -eu -o pipefail
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
ROOT="$(pwd)"
for t in python3 tar; do command -v $t >/dev/null || { echo "RED: $t missing on this host (this scenario needs it)"; exit 1; }; done
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/pm-20-permd}"
rm -rf "$RUN_DIR"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
HERE="$ROOT/host/tests/pm"
LO="${BITSOS_PORT_LO:-17000}"
FWD=$((LO + 20))
TOKEN="pm3-permd-scenario-token-61ad"
NAME=pm-permd
LOG="$RUN_DIR/serial.log"
QMP="$RUN_DIR/qmp.sock"

(cd user && env -u CARGO_TARGET_DIR -u RUSTUP_TOOLCHAIN cargo build -q --offline --release -p bitspkg --target-dir "$ROOT/target/user-host") \
    > "$RUN_DIR/build.log" 2>&1 || { tail -20 "$RUN_DIR/build.log"; echo "RED: host build"; exit 1; }
T="$RUN_DIR/tree"
mkdir -p "$T/bin" "$RUN_DIR/out"
cat > "$T/bin/probe" <<'SH'
#!/bin/sh
# pmprobe: what PM-3's scenario asks of a foreign program (each line says what it got, a refusal with the error).
case "$1" in
mic) if e=$( ( : < /dev/snd/pcmC0D0c ) 2>&1 ); then echo "mic opened"; else echo "mic refused: $e"; fi ;;
audio) if e=$( ( : > /dev/snd/pcmC0D0p ) 2>&1 ); then echo "audio opened"; else echo "audio refused: $e"; fi ;;
read) if e=$(cat "$2" 2>&1 > /dev/null); then echo "read ok"; else echo "read refused: $e"; fi ;;
*) echo "usage: probe mic|audio|read FILE"; exit 2 ;;
esac
SH
chmod 0755 "$T/bin/probe"
cat > "$T/package.toml" <<'TOML'
format = 1
name = "pmprobe"
version = "1"
en = "PM-3 test program"
program = "bin/probe"
TOML
"$ROOT/target/user-host/release/bitspkg" build "$T" --out "$RUN_DIR/out/pkg" > "$RUN_DIR/pkg-build.txt"
tar -cf "$RUN_DIR/pkg.tar" -C "$RUN_DIR/out" pkg

mcp_image --name "$NAME" --config-extra "token=$TOKEN;mcp_port=8765;loglevel=info;nvme_write=off" > "$RUN_DIR/image.log" 2>&1 \
    || { tail -30 "$RUN_DIR/image.log"; echo "RED: image"; exit 1; }
python3 -I -c 'import socket,sys; s=socket.socket(); s.settimeout(1); sys.exit(0 if s.connect_ex(("127.0.0.1", int(sys.argv[1]))) else 1)' "$FWD" \
    || { echo "RED: port $FWD is in use (lane range $LO + 20)"; exit 1; }
rm -f "$LOG" "$QMP"
cargo xtask qemu --name "$NAME" --net virtio --hostfwd "$FWD:8765" --timeout 900 --serial-log "$LOG" \
    -- -machine i8042=off -device qemu-xhci,id=xb -device usb-kbd,bus=xb.0,port=1,id=kbd1 -qmp "unix:$QMP,server=on,wait=off" \
    > "$RUN_DIR/qemu.out" 2>&1 &
QPID=$!
stop() {
    kill "$QPID" 2>/dev/null || true
    pf="target/xtask/qemu-$NAME.pid"
    if [ -f "$pf" ]; then
        pid="$(head -1 "$pf")"
        if tr '\0' ' ' < "/proc/$pid/cmdline" 2>/dev/null | grep -Eq -- "-name v2-[A-Za-z0-9]+-$NAME( |$)"; then kill "$pid" 2>/dev/null || true; fi
    fi
    wait "$QPID" 2>/dev/null || true
}
trap stop EXIT
python3 -I "$HERE/pm_permd_check.py" "$FWD" "$TOKEN" "$QMP" "$LOG" "$RUN_DIR/pkg.tar" "$ROOT/host/tests/mcp/qmp_type.py"

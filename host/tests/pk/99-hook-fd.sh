#!/bin/bash
# slow
# RV-6 on V2 (QEMU), with the real rights: root (typed into the console shell) installs jq from the fixture mirror
# (fixture-mirror.sh, built here in the run folder from the build host's pacman cache, read-only; never in git;
# served by python's http.server on 127.0.0.1 at the lane's port + 111, the guest's 10.0.2.2), its hooks run as
# uid 1000 and get their output folder from root as an open descriptor. Meanwhile a uid 1000 spy (started by root
# through chpst, so it is a plain process of the desktop's uid) tries, for as long as the hooks' work folder is
# there, to list it and the output folders by their paths, to put a link into an output folder and to read a run's
# stdout. Checked: the spy saw the work folder and reached nothing inside it, the hooks still made their outputs
# (ldconfig, localedef), the tree verifies, the outputs in the tree are root's store files and jq runs as uid 1000.
# What the spy finds through /proc (the hook process's descriptor 3) is printed, not judged: Linux lets any process
# of the same uid open another's descriptors there under every Yama scope (fs/proc/fd.c and base.c ask
# PTRACE_MODE_READ_FSCREDS, which yama_ptrace_access_check never gates), and RV-6 keeps the hooks on the desktop's
# uid; root's reads stay link-safe and bounded by the checked length. pk_hookfd_check.py. Ports: MCP + 110, HTTP + 111.
# proves: package hooks get their output folder only as root's open descriptor: a uid 1000 process reaches nothing of it by path while the hooks still write their outputs
# run: fullrun
# vcpus: 4
# mem: 4G
set -eu -o pipefail
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
# shellcheck source=host/tests/lib/mcp.bash
. host/tests/lib/mcp.bash
ROOT="$(pwd)"
for t in python3 repo-add vercmp bsdtar; do command -v $t >/dev/null || { echo "RED: $t missing on this host (this scenario needs it)"; exit 1; }; done
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/pk-99-hook-fd}"
mkdir -p "$RUN_DIR"
# Everything of an earlier run goes, except the runner's own output.log.
find "$RUN_DIR" -mindepth 1 -maxdepth 1 ! -name output.log -exec rm -rf {} +
RUN_DIR="$(realpath "$RUN_DIR")"
LO="${BITSOS_PORT_LO:-18500}"
FWD=$((LO + 110))
HTTP=$((LO + 111))
TOKEN="pk-hookfd-scenario-token-61c2"
NAME="pk-hookfd"
# shellcheck source=host/tests/mcp/lib.bash
. "$ROOT/host/tests/mcp/lib.bash"

bash host/tests/pk/fixture-mirror.sh "$RUN_DIR/mirror" > "$RUN_DIR/mirror.log" 2>&1 || { cat "$RUN_DIR/mirror.log"; echo "RED: fixture mirror"; exit 1; }
[ -f /usr/share/pacman/keyrings/archlinux.gpg ] || { echo "RED: the build host's pacman keyrings are missing"; exit 1; }
for p in "$FWD" "$HTTP"; do
    python3 -I -c 'import socket,sys; s=socket.socket(); s.settimeout(1); sys.exit(0 if s.connect_ex(("127.0.0.1", int(sys.argv[1]))) else 1)' "$p" \
        || { echo "RED: port $p is in use (lane range $LO)"; exit 1; }
done

QPID=""
SPID=""
cleanup() {
    if [ -n "$QPID" ]; then stop_run "$QPID" "$NAME"; fi
    if [ -n "$SPID" ]; then kill "$SPID" 2>/dev/null || true; wait "$SPID" 2>/dev/null || true; fi
    rm -f "target/xtask/$NAME.img"
}
trap cleanup EXIT
python3 -I -m http.server --bind 127.0.0.1 --directory "$RUN_DIR/mirror" "$HTTP" > "$RUN_DIR/http.log" 2>&1 &
SPID=$!

mcp_image --name "$NAME" --config-extra "token=$TOKEN;mcp_port=8765;loglevel=info;nvme_write=off;tz=UTC;screen=1280x800" > "$RUN_DIR/image.out" 2>&1 \
    || { tail -20 "$RUN_DIR/image.out"; echo "RED: image"; exit 1; }
log="$RUN_DIR/serial.log"
qmp="$RUN_DIR/q.qmp"
cargo xtask qemu --name "$NAME" --net virtio --hostfwd "$FWD:8765" --timeout 1200 --serial-log "$log" \
    --smp 4 --mem 4G \
    -- -machine i8042=off -device qemu-xhci,id=xb -device usb-kbd,bus=xb.0,port=1,id=kbd1 -qmp "unix:$qmp,server=on,wait=off" \
    > "$RUN_DIR/qemu.out" 2>&1 &
QPID=$!
if ! python3 -I host/tests/pk/pk_hookfd_check.py "$FWD" "$TOKEN" "$qmp" "$log" "$HTTP" | tee "$RUN_DIR/check.txt"; then
    grep -a "bitspkg\|bitsrun\|bwrap\|PANIC" "$log" | tail -40
    exit 1
fi
stop_run "$QPID" "$NAME"
QPID=""
if grep -aq "PANIC" "$log"; then echo "RED: the kernel panicked"; tail -20 "$log"; exit 1; fi
if grep -aq "$TOKEN" "$log"; then echo "RED: the token appears in the serial log (R8i)"; exit 1; fi
echo "RV-6 QEMU scenario: green (hooks as uid 1000 through root's descriptor, a uid 1000 spy reached nothing by path)"

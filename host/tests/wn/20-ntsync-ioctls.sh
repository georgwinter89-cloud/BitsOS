#!/usr/bin/env bash
# WN-1: the ntsync ioctls Wine 11 uses (compiled into the staged ntdll.so and wineserver, and called in WN-0's
# recordings) are V2's constants with Linux's numbers (tools/ntsync-ioctls.py). Their behaviour is SC-8's ktests
# (sc.ntsync.*) and abi-ntsync; that Wine on V2 really waits through /dev/ntsync is ul.wine.console's.
# Host only, a second. RED without a stage or objdump.
# proves: the ntsync ioctl numbers the staged Wine uses are V2's constants with Linux's numbers
# run: fullrun
# vcpus: 0
# mem: 0
set -euo pipefail
ROOT=${BITSOS_ROOT:-$(cd "$(dirname "$0")/../../.." && pwd)}
cd "$ROOT"
S=$(awk '$1 == "tree" && $2 == "wine" { sub(/^host:/, "", $3); print $3 }' user/packaging/manifest.txt)
command -v objdump >/dev/null || { echo "RED: objdump missing (install binutils)"; exit 1; }
[ -f "$S/lib/wine/x86_64-unix/ntdll.so" ] && [ -f "$S/bin/wineserver" ] \
  || { echo "RED: no staged Wine at '$S' (bash user/ports/wine-launcher/scripts/stage-v2.sh makes it)"; exit 1; }
exec python3 -I host/tests/wn/tools/ntsync-ioctls.py "$ROOT" "$S"

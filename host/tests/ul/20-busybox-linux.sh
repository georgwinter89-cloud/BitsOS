#!/bin/bash
# UL-3a: BusyBox on CachyOS, the oracle for the ul.bb.* ktests. Builds user/ports/busybox (offline: the one
# tarball must be in the download cache, see user/ports/README.md) and runs every case in
# user/ports/busybox/tests/ against its <case>.out transcript (tests/run-host.sh). No tarball or no sysroot: RED.
# proves: BusyBox built for V2 answers every case of user/ports/busybox/tests exactly as its transcript on Linux
# run: fullrun
# vcpus: 0
# mem: 0
set -eu
BITSOS_ROOT="${BITSOS_ROOT:-$(cd "$(dirname "$0")/../../.." && pwd)}"
P="$BITSOS_ROOT/user/ports/busybox"
if [ ! -f "${V2_SYSROOT:-$BITSOS_ROOT/user/sysroot/out/sysroot}/usr/lib/libc.a" ]; then
    echo "RED: musl sysroot missing (user/sysroot/build.sh)"
    exit 1
fi
if ! out=$(V2_OFFLINE=1 sh "$P/build.sh" 2>&1); then
    echo "$out" | tail -5
    if echo "$out" | grep -q "V2_OFFLINE=1"; then
        echo "RED: busybox tarball missing from the download cache (run user/ports/busybox/build.sh once)"
        exit 1
    fi
    exit 1
fi
echo "$out" | tail -1
sh "$P/tests/run-host.sh"
echo "busybox on CachyOS: green"

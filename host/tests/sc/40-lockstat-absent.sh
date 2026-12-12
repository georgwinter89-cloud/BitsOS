#!/bin/bash
# RV-15: the lock statistics (per-class counters and two clock reads per lock) exist only in the test kernel. The
# kernel is built as `update-release` and `image --release` build the everyday one (`cargo build -p kernel
# --release`, no feature, the kernel target flags of .cargo/config.toml; host/tests/sc/lean-build.bash) and as
# `--ktest` builds the test one (feature `ktest`, which turns on ksync's `lockstat`):
#  1. both build without a warning;
#  2. the everyday kernel's ksync has no statistics symbol (ksync::slots) and the kernel no report column
#     (hold_avg); the test kernel's has both (so the check sees them); the everyday `locks` answer says there are
#     none.
# Builds in target dirs of its own, so the gate's target is not rebuilt.
# proves: the kernel built as releases build it keeps no lock statistics while the ktest kernel does, both without warnings
# run: fullrun
# vcpus: 0
# mem: 0
set -eu
cd "$BITSOS_ROOT"
RUN="$BITSOS_RUN_DIR"
. host/tests/sc/lean-build.bash

build() { # tag, package[+features]
    lean_build "the $1 kernel" "lockstat-$1" "$2" kernel ""
    # The ksync this kernel build linked, as cargo names it (features unified over the whole kernel build).
    local libs
    libs=$(grep '"reason":"compiler-artifact"' "$RUN/build-lockstat-$1.json" | grep '"name":"ksync"' \
        | grep -o '"[^"]*/libksync-[^"]*\.rlib"' | tr -d '"' | sort -u || true)
    [ "$(printf '%s' "$libs" | grep -c .)" = 1 ] && [ -f "$libs" ] \
        || { bad "the $1 kernel: ksync libraries '${libs//$'\n'/ }', expected one"; return; }
    cp "$libs" "$RUN/lockstat-$1-libksync.rlib"
}
build everyday kernel
build test kernel+ktest
E="$RUN/lockstat-everyday-libksync.rlib" T="$RUN/lockstat-test-libksync.rlib"
EK="$RUN/lockstat-everyday-kernel" TK="$RUN/lockstat-test-kernel"
[ -f "$E" ] && [ -f "$T" ] && [ -f "$EK" ] && [ -f "$TK" ] || { echo "FAIL no kernels to compare"; exit 1; }

ne=$(nm -C "$E" 2>/dev/null | grep -c 'ksync::slots' || true)
nt=$(nm -C "$T" 2>/dev/null | grep -c 'ksync::slots' || true)
se=$(grep -ac 'hold_avg' "$EK" || true)
st=$(grep -ac 'hold_avg' "$TK" || true)
[ "$ne" = 0 ] && ok "everyday: no statistics symbol" || bad "everyday: $ne ksync::slots symbols"
[ "$se" = 0 ] && ok "everyday: no statistics column" || bad "everyday: the report's hold_avg column is there"
[ "$nt" -gt 0 ] && [ "$st" -gt 0 ] && ok "test: $nt statistics symbols and the report column (the check sees them)" \
    || bad "test: $nt statistics symbols, $st report columns (expected some)"
grep -aq 'statistics=off' "$EK" && ok "everyday: the locks answer says there are none" || bad "everyday: no 'statistics=off' answer"
exit $fail

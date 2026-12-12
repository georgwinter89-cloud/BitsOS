#!/bin/bash
# slow
# SC-9: the measuring build (--cfg bitsos_fd_measure, FD-1) leaves nothing in a release kernel without the cfg.
# Two lean release kernels (fat LTO, one codegen unit, --cfg bitsos_no_ktests, the kernel target flags of
# .cargo/config.toml), one with the cfg:
#  1. both build;
#  2. the plain one has no hook symbol and no hook string, the measuring one has them (so the check sees them);
#  3. the syscall entry, the user trap/execute stubs and all interrupt vector stubs disassemble identically.
# Builds in target dirs of its own, so the gate's target is not rebuilt.
# proves: a release kernel built without the measuring cfg has no hook symbol or string, and its entry and interrupt stubs disassemble identically to the plain build
# run: fullrun
# vcpus: 0
# mem: 0
set -eu
cd "$BITSOS_ROOT"
RUN="$BITSOS_RUN_DIR"
. host/tests/sc/lean-build.bash

build() { # tag, extra rustflags
    lean_build "the $1 lean release kernel" "fdcmp-$1" kernel kernel "--cfg bitsos_no_ktests $2" \
        CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
}
build plain ""
build measure "--cfg bitsos_fd_measure"
P="$RUN/fdcmp-plain-kernel" M="$RUN/fdcmp-measure-kernel"
[ -f "$P" ] && [ -f "$M" ] || { echo "FAIL no kernels to compare"; exit 1; }

# 2. Hook symbols and strings.
SYMS='hal::prof::|proc::mcp_run::prof::|sched_mcp::idle_tool::|sched::cstate::measure::|hal::entry::steps::'
STRS='idle_mode|sched\.idle\.c1_entries|sched\.idle\.c2_ns'
np=$(nm -C "$P" | grep -cE "$SYMS" || true)
nm_=$(nm -C "$M" | grep -cE "$SYMS" || true)
sp=$(grep -acE "$STRS" "$P" || true)
sm=$(grep -acE "$STRS" "$M" || true)
[ "$np" = 0 ] && ok "plain: no hook symbol" || bad "plain: $np hook symbols"
[ "$sp" = 0 ] && ok "plain: no hook string" || bad "plain: $sp hook strings"
[ "$nm_" -gt 0 ] && [ "$sm" -gt 0 ] && ok "measure: $nm_ hook symbols, $sm hook strings (the check sees them)" \
    || bad "measure: $nm_ hook symbols, $sm hook strings (expected some)"

# 3. The asm stubs: addresses, rip offsets and branch targets normalized.
dis() { # kernel, symbol
    objdump -d -M intel --no-show-raw-insn --disassemble="$2" "$1" | sed -n '/^[0-9a-f]* <'"$2"'>:/,/^$/p' \
        | sed -E 's/^ *[0-9a-f]+:\t//; s/0x[0-9a-f]+//g; s/[0-9a-f]{16}//g; s/<[^>]*>//g'
}
for s in hal_syscall_entry hal_trap_from_user hal_user_execute hal_vec_base; do
    dis "$P" "$s" > "$RUN/p-$s.s"
    dis "$M" "$s" > "$RUN/m-$s.s"
    n=$(grep -c . "$RUN/p-$s.s" || true)
    if [ "$n" -lt 3 ]; then
        bad "$s: not found in the plain kernel"
    elif cmp -s "$RUN/p-$s.s" "$RUN/m-$s.s"; then
        ok "$s: $n lines, identical with and without the cfg"
    else
        bad "$s differs with the cfg ($(diff "$RUN/p-$s.s" "$RUN/m-$s.s" | grep -c '^[<>]') lines)"
    fi
done
exit $fail

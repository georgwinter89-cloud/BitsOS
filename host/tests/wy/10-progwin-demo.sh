#!/bin/bash
# FP-1: the test program of program windows (user/tools/progwin-demo), built as its program file holds it (static musl),
# against bitscomp's end of the line: bitscomp's host test `the_built_demo_program_draws_its_window` (ignored in
# the plain host run, it needs the built program) starts it with the session's environment, takes its line, checks
# that its window shows what host/tests/wy/progwin-demo.expected lists, clicks a button and closes the window.
# No QEMU, no GPU; under a minute once built.
# proves: the built test program finds the socket where bitscomp's link::socket_path puts it, draws its expected window, echoes a click and ends cleanly when its window closes
# run: gate
# vcpus: 0
# mem: 0
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
ROOT="$(pwd)"
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/wy-10-progwin-demo}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
(cd user && cargo build -q --release --offline --locked --target x86_64-unknown-linux-musl -p progwin-demo --example progwin-demo --target-dir "$TARGET")
DEMO="$TARGET/x86_64-unknown-linux-musl/release/examples/progwin-demo"
[ -x "$DEMO" ] || { echo "FAIL: no built progwin-demo at $DEMO"; exit 1; }
cd user/services/bitscomp
PROGWIN_DEMO="$DEMO" BITSCOMP_GPU_ROOT="${BITSCOMP_GPU_ROOT:-/usr}" cargo test -q --release --offline --locked --target-dir "$TARGET/bitscomp" \
    pwin::demo_tests::the_built_demo_program_draws_its_window -- --ignored --exact 2>&1 | tee "$RUN_DIR/test.txt"
grep -q "test result: ok. 1 passed" "$RUN_DIR/test.txt" || { echo "FAIL: the test did not pass"; exit 1; }
echo "PASS: progwin-demo draws its window against bitscomp"

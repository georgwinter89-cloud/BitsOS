#!/usr/bin/env bash
# WF (wave 63): Notepad's window without Wine's caption, on the build host, no QEMU (bitscomp needs a GPU there,
# DECISIONS 18.11.; its App runs in a host test instead). The image keeps xkeyboard-config's layout registry
# (rules/evdev.xml: without it Wine's Wayland driver drops the keyboard), the staged Wine carries
# user/ports/wine-wayland's rebuilt driver, and the real staged Wine's Notepad against bitscomp's App in-process
# (bitscomp's host test wine_notepad_asks_for_server_side_decoration_and_its_float_takes_its_size, #[ignore]d
# there and fed from here): Wine binds the keyboard and parses the layouts, asks for server-side decoration and is
# granted it, its geometry is its visible rect (win32u's window rect minus caption and frame), its floating frame
# takes that size, and BitsOS's close ends it. Wine runs in a private /dev (bwrap: only /dev/ntsync of the host's
# devices). Read from the protocol, never from the picture or imitated keys (Georg 17.11.); Georg's look and typing
# are plan/guides/wine.md's. RED without a stage or without the rebuilt driver: a test that cannot run is not green.
# proves: Wine's Notepad binds the keyboard, asks bitscomp for server-side decoration and gets it, shows only its visible rect as geometry, and its floating frame takes that size
# run: gate
# vcpus: 0
# mem: 0
set -uo pipefail
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
S=${WINE_STAGE:-/var/tmp/claude-v2/stage/wine}
WW=user/ports/wine-wayland/out
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/wn-50-window}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
[ -x "$S/bin/wine" ] || { echo "RED: no stage at $S (bash user/ports/wine-launcher/scripts/stage-v2.sh makes it)"; exit 1; }
[ -f "$WW/VERSION" ] || { echo "RED: no rebuilt Wayland driver in $WW (sh user/ports/wine-wayland/build.sh)"; exit 1; }
command -v bwrap >/dev/null || { echo "RED: bwrap missing on this host"; exit 1; }
[ -c /dev/ntsync ] || { echo "RED: this host has no /dev/ntsync (Linux 6.14+, ntsync module)"; exit 1; }
fails=0
check() { if (eval "$2"); then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); fi; }

X=/usr/share/xkeyboard-config-2/rules/evdev.xml
check "the image keeps xkeyboard-config's layout registry (manifest: data $X), and this host has it" \
  'grep -qx "data $X host:$X" user/packaging/manifest.txt && [ -s "$X" ]'
check "the stage carries user/ports/wine-wayland's driver (its three files)" \
  'for f in x86_64-unix/winewayland.so x86_64-windows/winewayland.drv i386-windows/winewayland.drv; do cmp -s "$S/lib/wine/$f" "$WW/$f" || exit 1; done'

# A fresh prefix, made without a display (no setup window), as 05-stage.sh makes its own.
P=$RUN_DIR/prefix
rm -rf "$P" "$RUN_DIR/home" "$RUN_DIR/xdg"
mkdir -p "$RUN_DIR/home"
wine() {
  bwrap --die-with-parent --dev-bind / / --dev /dev --dev-bind /dev/ntsync /dev/ntsync env -i PATH=/usr/bin HOME="$RUN_DIR/home" WINEPREFIX="$P" \
    WINEDEBUG=-all WINEDLLOVERRIDES="mscoree,mshtml=" LD_LIBRARY_PATH="$S/lib" "$@"
}
wine "$S/bin/wine" wineboot --init >"$RUN_DIR/prefix.log" 2>&1 && wine "$S/bin/wineserver" -w
check "a fresh prefix for Notepad (wineboot --init without a display)" '[ -f "$P/drive_c/windows/system32/notepad.exe" ]'

T=wine_window_tests::wine_notepad_asks_for_server_side_decoration_and_its_float_takes_its_size
(cd user/services/bitscomp && WINE_STAGE="$S" WN_RUN_DIR="$RUN_DIR" WN_PREFIX="$P" BITSCOMP_GPU_ROOT=/usr \
  CARGO_TARGET_DIR="$PWD/../../../target/bitscomp" cargo test -q --offline -- --ignored --exact "$T") >"$RUN_DIR/test.log" 2>&1
rc=$?
wine "$S/bin/wineserver" -k >/dev/null 2>&1
check "Notepad against bitscomp: keyboard, server-side decoration, geometry = visible rect, the float's size, closed ($RUN_DIR/test.log)" \
  '[ $rc = 0 ] && grep -q "^test result: ok. 1 passed" "$RUN_DIR/test.log"'
[ $rc = 0 ] || grep -E "panicked|assert" -A3 "$RUN_DIR/test.log" | head -20
[ -f "$RUN_DIR/compositor.txt" ] && sed 's/^/     /' "$RUN_DIR/compositor.txt"
[ $fails = 0 ] && echo "GREEN: wn/50-window" || { echo "RED: wn/50-window ($fails)"; exit 1; }

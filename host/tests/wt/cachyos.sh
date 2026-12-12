#!/usr/bin/env bash
# helper: run by hand or by the desk (README.md); it measures and judges nothing
# WT (step 57a): winetest on CachyOS with the same Wine V2 gets: the staged tree (/var/tmp/claude-v2/stage/wine, the
# signed package's bytes), the same launcher under BusyBox's sh, the same wt-loop.sh. The Windows folder is a
# throwaway one under OUT (a scratch data volume a fake mount table calls ext4 rw), never the user's ~/.wine. Wine
# runs in a private /dev (bwrap: only /dev/ntsync of the host's devices) and without a display, so it reaches no GPU
# (never the RX 9070 XT), disk or input device; d3d and window tests fail or skip on both sides alike.
# The box shows the host read-only and lets Wine write only OUT/fake and its own /tmp (OUT/fake/tmp, where both boxes
# find the wineserver's socket): winetest's thousands of foreign tests reach no stage tree, no other agent's folder
# under /var/tmp/claude-v2 and no home. Each item's box has its own PID namespace and dies with its parent, so nothing
# it started outlives it; inside, box.sh waits for the Windows folder's wineserver after the launcher, as V2's ends by
# itself 3 s after the last program, saving the registry. WT_KILL runs in the host's PID namespace (it must see the
# server of a box that is still running).
# The data volume and the launcher's environment are wn/05-stage.sh's (host/tests/wn/tools/fake-volume.bash); the two
# differ in the box: wn's few scripted runs write in a writable host, winetest's box is read-only but for OUT/fake.
# Usage: cachyos.sh WINETEST.EXE OUT LIST
#   LIST: one item per line (module, module:unit, or "-" for the whole set). A second call with the same OUT goes on
#   where the first stopped (the loop skips finished items). OUT/rows.tsv is wt_rows.py's table of OUT/work.
set -euo pipefail
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
[ $# = 3 ] || { echo "usage: cachyos.sh WINETEST.EXE OUT LIST"; exit 2; }
EXE=$(realpath "$1"); OUT=$(realpath -m "$2"); LIST=$(realpath "$3")
S=${WINE_STAGE:-/var/tmp/claude-v2/stage/wine}
L=$PWD/user/ports/wine-launcher/bitsos/wine
BB=$PWD/user/ports/busybox/out/busybox
# shellcheck source=host/tests/lib-wait.bash
. host/tests/lib-wait.bash
[ -x "$S/bin/wine" ] || { echo "RED: no stage at $S (bash user/ports/wine-launcher/scripts/stage-v2.sh makes it)"; exit 1; }
for t in bwrap python3; do command -v $t >/dev/null || { echo "RED: $t missing on this host"; exit 1; }; done
[ -x "$BB" ] || { echo "RED: no BusyBox build ($BB): user/ports/busybox/build.sh"; exit 1; }
[ -c /dev/ntsync ] || { echo "RED: this host has no /dev/ntsync (Linux 6.14+, ntsync module)"; exit 1; }
F=$OUT/fake
W=$F/data/wt
# shellcheck source=host/tests/wn/tools/fake-volume.bash
. host/tests/wn/tools/fake-volume.bash
fake_volume "$F" "$OUT/laufwerke-build.log"
mkdir -p "$F/tmp" "$W/work"
fake_env "$F"
cmp -s "$EXE" "$W/winetest.exe" || cp "$EXE" "$W/winetest.exe"
cmp -s "$LIST" "$W/work/list.txt" || cp "$LIST" "$W/work/list.txt"
cat >"$F/box.sh" <<EOF
# Written by cachyos.sh: inside an item's box, the launcher, then the wait for the folder's wineserver.
"\$@"; rc=\$?
env -i WINEPREFIX=$F/data/windows $S/bin/wineserver -w
exit \$rc
EOF
BOX="bwrap --ro-bind / / --dev /dev --dev-bind /dev/ntsync /dev/ntsync --bind $F $F --bind $F/tmp /tmp"
ITEM="$BOX --unshare-pid --die-with-parent --proc /proc"
export WT_WINE="$ITEM $BB sh $F/box.sh ${FAKE_ENV[*]}"
export WT_KILL="$BOX env -i WINEPREFIX=$F/data/windows $S/bin/wineserver -k"
# What an item's box shows of /dev and which paths it may write, for the record (20-cachyos-standin.sh checks both):
# coreutils' test asks access(2), which answers EROFS on a read-only bind (BusyBox's test reads only the mode bits).
$ITEM ls /dev >"$OUT/dev.txt"
for p in "$F" /tmp "$S" /var/tmp "$HOME" "$PWD"; do
  if $ITEM test -w "$p"; then echo "writable $p"; else echo "read-only $p"; fi
done >"$OUT/box.txt"
echo "wt: CachyOS, Wine $(cut -d' ' -f2 "$S/VERSION.txt" | head -n 1), winetest $(sha256sum "$EXE" | cut -c1-16), $(grep -c . "$LIST") item(s), work $W/work"
# The loop in the background, so a signal to this script reaches it (bash runs a trap only after its foreground child).
nice -n 19 "$BB" sh host/tests/wt/wt-loop.sh "$W/work" "$W/winetest.exe" bitsos-cachyos "$QUIET_S" &
LOOP=$!
trap 'kill -TERM $LOOP 2>/dev/null; wait $LOOP; exit 143' INT TERM
wait $LOOP
trap - INT TERM
nice -n 19 python3 -I host/tests/wt/wt_rows.py "$W/work" >"$OUT/rows.tsv"
echo "wt: rows: $OUT/rows.tsv ($(($(wc -l <"$OUT/rows.tsv") - 1)) units)"

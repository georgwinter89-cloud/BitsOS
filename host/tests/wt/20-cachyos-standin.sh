#!/usr/bin/env bash
# WT (step 57a): the CachyOS half of the winetest comparison (cachyos.sh) end to end with the real Wine, host only,
# about a minute, no QEMU. In place of WineHQ's winetest it runs standin/winetest-standin.c, built here with
# mingw-w64: it takes winetest's arguments and writes winetest's report lines, its units are real Windows code in
# child processes (files in %TEMP%, a failure, an access violation, a TCP connection over 127.0.0.1). Checks: the
# whole set as one item and single items as the loop splits them, every verdict through the staged Wine and the same
# launcher V2 runs (passed, failed, crashed with Wine's 0xc0000005), the Windows folder a throwaway one under the run
# folder, and Wine's box with no device but /dev/ntsync (no GPU: never the RX 9070 XT, no disk, no input), the host
# read-only in it but for the run's own folder and /tmp (the Wine stage, /var/tmp, the home and the worktree not
# writable). The whole set needs winetest's contact address (-m), which the loop gives it. A TERM to cachyos.sh in the
# middle of a unit that never ends stops the loop, leaves the item to run again and no process of the box behind.
# RED without the Wine stage or mingw-w64: a test that cannot run is not green (CONTRACTS §4).
# proves: the CachyOS half of the winetest comparison runs Windows test units through the staged Wine and its launcher in a throwaway folder without devices and records every verdict
# run: fullrun
# vcpus: 0
# mem: 0
set -uo pipefail
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
H=host/tests/wt
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/wt-20-cachyos-standin}"
rm -rf "$RUN_DIR"; mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
command -v x86_64-w64-mingw32-gcc >/dev/null || { echo "RED: x86_64-w64-mingw32-gcc missing on this host (pacman: mingw-w64-gcc)"; exit 1; }
LC_ALL=C x86_64-w64-mingw32-gcc -O1 -Wall -Wextra -Werror -o "$RUN_DIR/winetest-standin.exe" $H/standin/winetest-standin.c -lws2_32 \
  >"$RUN_DIR/build.log" 2>&1 || { cat "$RUN_DIR/build.log"; echo "RED: the stand-in does not build"; exit 1; }
fails=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); fi; }
row() { awk -F'\t' -v u="$2" -v i="$3" '$1 == u && $11 == i { print $2, $3, $4, $9 }' "$1"; }

printf -- '-\n' >"$RUN_DIR/all.txt"
bash $H/cachyos.sh "$RUN_DIR/winetest-standin.exe" "$RUN_DIR/a" "$RUN_DIR/all.txt" >"$RUN_DIR/a.txt" 2>&1; rc=$?
cat "$RUN_DIR/a.txt"
[ $rc = 0 ] || { echo "RED: cachyos.sh (the whole set) ended $rc"; exit 1; }
a=$RUN_DIR/a/rows.tsv
check "the whole set as one item: four units" '[ "$(tail -n +2 "$a" | wc -l)" = 4 ]'
check "passed: files in %TEMP% (6 tests), a TCP connection over 127.0.0.1 (9 tests)" \
  '[ "$(row "$a" standin:pass -)" = "passed 6 0 0" ] && [ "$(row "$a" standin:sock -)" = "passed 9 0 0" ]'
check "failed: one failure of two, its line first" \
  '[ "$(row "$a" standin:fail -)" = "failed 1 1 1" ] && grep -q "Test failed: this unit fails on purpose" "$a"'
check "crashed: the access violation's NTSTATUS through Wine (0xc0000005)" '[ "$(row "$a" standin:crash -)" = "crashed 0 0 -1073741819" ]'
check "the Windows folder is a throwaway one under the run folder" '[ -s "$RUN_DIR/a/fake/data/windows/system.reg" ]'
check "Wine's box has no device but /dev/ntsync and the basic ones (no dri, nvme, sd, input, snd)" \
  'grep -qx ntsync "$RUN_DIR/a/dev.txt" && ! grep -Eq "^(dri|nvme|sd|input|snd|kfd|hidraw)" "$RUN_DIR/a/dev.txt"'
F=$RUN_DIR/a/fake
check "Wine's box writes only its run folder and its /tmp; the stage, /var/tmp, the home and the worktree are read-only" \
  '[ "$(cut -d" " -f1 "$RUN_DIR/a/box.txt" | tr "\n" " ")" = "writable writable read-only read-only read-only read-only " ] && grep -qx "writable $F" "$RUN_DIR/a/box.txt" && grep -qx "read-only $PWD" "$RUN_DIR/a/box.txt"'
printf 'standin:fail\nstandin:sock\n' >"$RUN_DIR/split.txt"
bash $H/cachyos.sh "$RUN_DIR/winetest-standin.exe" "$RUN_DIR/b" "$RUN_DIR/split.txt" >"$RUN_DIR/b.txt" 2>&1; rc=$?
cat "$RUN_DIR/b.txt"
b=$RUN_DIR/b/rows.tsv
check "single units as items, each with winetest's test argument" \
  '[ $rc = 0 ] && [ "$(row "$b" standin:fail standin:fail)" = "failed 1 1 1" ] && [ "$(row "$b" standin:sock standin:sock)" = "passed 9 0 0" ] && [ "$(tail -n +2 "$b" | wc -l)" = 2 ]'
bash $H/cachyos.sh "$RUN_DIR/winetest-standin.exe" "$RUN_DIR/b" "$RUN_DIR/split.txt" >"$RUN_DIR/b2.txt" 2>&1
check "a second call with the same folder runs nothing again" 'grep -q "^wt: done: 0 item(s) now, 2 in the list" "$RUN_DIR/b2.txt"'

# A stop in the middle: a unit that never ends, then a TERM to cachyos.sh once the unit started.
printf 'standin:hang\n' >"$RUN_DIR/hang.txt"
bash $H/cachyos.sh "$RUN_DIR/winetest-standin.exe" "$RUN_DIR/c" "$RUN_DIR/hang.txt" >"$RUN_DIR/c.txt" 2>&1 &
cpid=$!
R=$RUN_DIR/c/fake/data/wt/work/items/standin@hang/report.txt
# shellcheck source=host/tests/lib-wait.bash
. host/tests/lib-wait.bash
size=-1 still=0
until grep -q "^standin:hang start" "$R" 2>/dev/null || [ $still -ge "$QUIET_S" ] || ! kill -0 $cpid 2>/dev/null; do
  now=$(cat "$RUN_DIR/c.txt" "$R" 2>/dev/null | wc -c)
  if [ "$now" = "$size" ]; then still=$((still + 1)); else still=0 size=$now; fi
  sleep 1
done
check "the unit that never ends started" 'grep -q "^standin:hang start" "$R"'
kill -TERM $cpid 2>/dev/null
wait $cpid; rc=$?
cat "$RUN_DIR/c.txt"
check "a TERM to cachyos.sh stops the loop in the item (exit 143) and leaves it without rc" \
  '[ $rc = 143 ] && grep -q "^wt: stopped by a signal in item standin:hang" "$RUN_DIR/c.txt" && [ ! -e "$RUN_DIR/c/fake/data/wt/work/items/standin@hang/rc" ]'
sleep 2
# A wineserver or Wine child left behind need not name the box in its command line, but its environment does: the
# launcher's WINE_* paths and WINEPREFIX lie on the fake volume (only this user's processes can be read, and only
# they could be the box's).
left() {
  pgrep -f "$RUN_DIR/c/fake"
  for e in /proc/[0-9]*/environ; do
    [ -O "$e" ] || continue
    { tr '\0' '\n' <"$e"; } 2>/dev/null | grep -qF "=$RUN_DIR/c/fake" && echo "${e%/environ}"
  done
}
check "no process of the stopped box is left, by command line or environment (its own PID namespace died with it)" \
  '[ -z "$(left | tee "$RUN_DIR/c.left")" ]'
if [ $fails != 0 ]; then echo "RED: $fails check(s) failed (run folder $RUN_DIR)"; exit 1; fi
rm -rf "$RUN_DIR/a/fake" "$RUN_DIR/b/fake" "$RUN_DIR/c/fake"
echo "GREEN: the CachyOS half of the winetest comparison with the real Wine"

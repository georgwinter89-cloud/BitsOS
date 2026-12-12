#!/usr/bin/env bash
# WT (step 57a): the winetest comparison's own parts, host only, about half a minute, no Wine, no QEMU. (1) wt_rows.py
# and wt_compare.py on recorded reports: fixtures/cachyos-a.report is cut from a real winetest report WineHQ
# published (README.md names it), the other fixtures are edits of it that give every verdict: passed, failed, crashed
# (an NTSTATUS exit), timed out (winetest's 258, and a unit cut off by the loop's silence end), skipped, an item with
# no report, flaky on CachyOS (the two runs disagree), flaky on V2 (passes when run alone), missing on V2, not passed
# on CachyOS; the gap table and every unit's class must be the expected ones, the causes counted from the syscall
# snapshots with the Wine ktest's ACCEPTED answers left out, the most common cause first; the real report's verdicts
# and counts against WineHQ's own summary.txt lines of the same units (fixtures/cachyos-a.summary.txt). (2)
# wt-loop.sh under BusyBox's sh (the shell it has on V2) with a fake launcher: an item per winetest call with the
# snapshots around it, an item that stays silent ended and the Windows folder's server ended after it, an item whose
# output passes the loop's size cap ended, an item without a report, the whole set with winetest's contact address,
# a second run that skips what is done and runs what is not, and a TERM in the middle of an item. (3) The two halves'
# drivers that only fullrun's wt/20 and wt/30 run (cachyos.sh, v2.sh, wt_v2.py) at least parse, so a slip in them
# shows in the gate.
# proves: the winetest comparison classifies every unit verdict as WineHQ counts it and orders the gaps by cause, and its loop snapshots each item, ends a silent or flooding one, stops on a signal and resumes where it stopped
# run: gate
# vcpus: 0
# mem: 0
set -uo pipefail
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
H=host/tests/wt
F=$H/fixtures
BB=$PWD/user/ports/busybox/out/busybox
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/wt-10-compare}"
rm -rf "$RUN_DIR"; mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
command -v python3 >/dev/null || { echo "RED: python3 missing on this host"; exit 1; }
[ -x "$BB" ] || { echo "RED: no BusyBox build ($BB): user/ports/busybox/build.sh"; exit 1; }
fails=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); fi; }
rows() { python3 -I $H/wt_rows.py "$@"; }

# (1) The reports.
for x in cachyos-a.report cachyos-b.report v2 v2-alone; do
  rows "$F/$x" >"$RUN_DIR/$x.tsv" 2>"$RUN_DIR/$x.err" || { cat "$RUN_DIR/$x.err"; echo "RED: wt_rows.py $x"; exit 1; }
done
a=$RUN_DIR/cachyos-a.report.tsv
row() { awk -F'\t' -v u="$2" '$1 == u { print $2, $3, $4, $5, $6, $7, $8, $9 }' "$1"; }
check "a real report: 13 units, every one with its done line" '[ "$(tail -n +2 "$a" | wc -l)" = 13 ]'
# summary.txt: "- module unit executed todo failures flaky skipped source"; failed with a failure, skipped when
# nothing ran and something was skipped, else passed (WineHQ's verdict).
winehq=$(awk 'NR > 1 { r = $6 > 0 ? "failed" : ($4 == 0 && $8 > 0 ? "skipped" : "passed"); print $2 ":" $3, r, $4 - $6, $6, $8, $5 }' "$F/cachyos-a.summary.txt" | sort)
ours=$(tail -n +2 "$a" | awk -F'\t' '{ print $1, $2, $3, $4, $5, $6 }' | sort)
check "the real report's 13 verdicts and counts (passed, failed, skipped, todo) are WineHQ's own (its summary.txt)" \
  '[ "$(echo "$winehq" | wc -l)" = 13 ] && [ "$winehq" = "$ours" ]'
check "passed: activeds 73 tests" '[ "$(row "$a" activeds:activeds)" = "passed 73 0 0 0 0 0 0" ]'
check "passed with skips and todos (adsldp:ldap 21 tests, 2 skipped; adsldp:sysinfo 2 todo)" \
  '[ "$(row "$a" adsldp:ldap)" = "passed 21 0 2 0 0 0 0" ] && [ "$(row "$a" adsldp:sysinfo)" = "passed 20 0 0 2 0 0 0" ]'
check "failed: conhost.exe:tty, 54 failures of 8354, exit 54" '[ "$(row "$a" conhost.exe:tty)" = "failed 8300 54 0 4 0 0 54" ]'
check "skipped: cryptext, no test ran, one skip" '[ "$(row "$a" cryptext:cryptext)" = "skipped 0 0 1 0 0 0 0" ]'
v=$RUN_DIR/v2.tsv
check "crashed: an NTSTATUS exit (0xc0000005), its first lines name it" \
  '[ "$(row "$v" adsldp:sysinfo)" = "crashed 0 1 0 2 1 0 -1073741819" ] && grep -q "(ended with 0xc0000005)" "$v"'
check "timed out: winetest's own 258" '[ "$(row "$v" advapi32:cred)" = "timeout 0 0 0 0 0 1 258" ]'
check "timed out: a unit the loop cut off for silence (no done line)" '[ "$(row "$v" cmd.exe:batch)" = "timeout 0 0 0 4 0 1 -" ]'
check "an item without a report is a row of its own with the launcher's code" '[ "$(row "$v" dnsapi)" = "noreport 0 0 0 0 0 0 wine:1" ]'
check "the item's new unanswered calls, most first, ACCEPTED's rseq left out" \
  '[ "$(awk -F"\t" '"'"'$1 == "adsldp:ldap" { print $12 }'"'"' "$v")" = "sockopt level=6 optname=3 (+3), enosys io_uring_setup (+1)" ] && [ "$(awk -F"\t" '"'"'$1 == "advapi32:cred" { print $12 }'"'"' "$v")" = "-" ]'
# /proc/bitsos/syscalls names an unanswered number by crates/uapi/src/nr.rs::name, else "?": an ACCEPTED "enosys X"
# with no such name never matches (wave 63's V2 run counted userfaultfd as "?").
unnamed=$(sed -n '/const ACCEPTED/,/^];/p' crates/userland/src/ktests/wine.rs | sed -n 's/.*("enosys \([a-z0-9_]*\)".*/\1/p' |
  while read -r n; do grep -q "=> \"$n\"," crates/uapi/src/nr.rs || echo "$n"; done)
check "every ACCEPTED enosys name is a name of V2's syscall table (else it counts as ?)" '[ -z "$unnamed" ]'
python3 -I $H/wt_compare.py --cachyos "$a" --cachyos "$RUN_DIR/cachyos-b.report.tsv" --v2 "$v" --alone "$RUN_DIR/v2-alone.tsv" \
  --out "$RUN_DIR/cmp" >"$RUN_DIR/cmp.txt" 2>&1 || { cat "$RUN_DIR/cmp.txt"; echo "RED: wt_compare.py"; exit 1; }
check "every unit's class is the expected one (gap, flaky on either side, skipped or missing on V2, not passed on CachyOS)" \
  'diff -u "$F/expected-units.tsv" "$RUN_DIR/cmp/units.tsv" >"$RUN_DIR/units.diff"'
check "the gap table is the expected one, its rows by cause, the most common first" \
  'diff -u "$F/expected-gaps.tsv" "$RUN_DIR/cmp/gaps.tsv" >"$RUN_DIR/gaps.diff"'
check "gaps.md: the counts, then the causes with the shared one first" \
  'grep -qx "gap 5, skipped-v2 1, flaky-v2 1, flaky-cachyos 1, both-pass 2, cachyos-not-pass 2, v2-missing 1" "$RUN_DIR/cmp/gaps.md" && [ "$(grep -A3 "^| cause | units" "$RUN_DIR/cmp/gaps.md" | sed -n 3p)" = "| sockopt level=6 optname=3 | 2 | adsldp:ldap, adsldp:sysinfo |" ]'
python3 -I $H/wt_compare.py --cachyos "$a" --v2 "$v" --out "$RUN_DIR/one" >/dev/null 2>&1
check "one CachyOS run: the table says flaky units cannot be told apart" 'grep -q "1 CachyOS run: flaky units cannot be told apart" "$RUN_DIR/one/gaps.md"'

# (2) The loop under BusyBox's sh, with a fake launcher that answers by item.
W=$RUN_DIR/loop
mkdir -p "$W/work"
printf 'pass\nhang\nnoreport\nflood\n-\n' >"$W/work/list.txt"
cat >"$W/syscalls" <<'EOF'
 425 io_uring_setup       calls=0 errors=0 ENOSYS
usercopy fast_path=1
EOF
cat >"$W/wine" <<'EOF'
# The fake launcher: --console EXE -c -t TAG -o REPORT ITEM
W=${0%/*}
[ "$1 $3 $4 $6" = "--console -c -t -o" ] || { echo "fake wine: unexpected arguments $*"; exit 2; }
echo "$8" >>"$W/calls"
case $8 in
  pass)
    printf ' 425 io_uring_setup       calls=2 errors=2 ENOSYS\nusercopy fast_path=1\n' >"$W/syscalls"
    printf 'Test output:\npass:unit start dlls/pass/tests/unit.c\n0010:unit: 5 tests executed (0 marked as todo, 0 as flaky, 0 failures), 0 skipped.\npass:unit:0010 done (0) in 0s 80B\n' >"$7"
    exit 0 ;;
  hang) printf 'Test output:\nhang:unit start dlls/hang/tests/unit.c\n' >"$7"; echo $$ >"$W/hang.pid"; exec sleep 1000 ;;
  # 300 MB of output at once, a sparse file (no disk), then nothing: only the size cap ends it.
  flood) printf 'Test output:\nflood:unit start dlls/flood/tests/unit.c\n' >"$7"; truncate -s 300M /proc/self/fd/1; exec sleep 1000 ;;
  -m)
    [ "$9" = none@invalid ] || { echo "fake wine: the whole set without winetest's contact address"; exit 2; }
    printf 'Test output:\nall:unit start dlls/all/tests/unit.c\n0010:unit: 1 tests executed (0 marked as todo, 0 as flaky, 0 failures), 0 skipped.\nall:unit:0010 done (0) in 0s 80B\n' >"$7"
    exit 0 ;;
  *) echo "wine: no data volume"; exit 1 ;;
esac
EOF
loop() { WT_WINE="$BB sh $W/wine" WT_KILL="$BB touch $W/killed" WT_SYSCALLS="$W/syscalls" "$BB" sh $H/wt-loop.sh "$W/work" /x/winetest64.exe bitsos 2 >>"$W/loop.txt" 2>&1; }
loop; rc=$?
check "the loop ends 0 and says each item" '[ $rc = 0 ] && grep -q "^wt: 1/5 pass rc=0" "$W/loop.txt" && grep -q "^wt: 3/5 noreport rc=1" "$W/loop.txt"'
check "an item: winetest's report, the snapshots before and after, rc written last" \
  '[ -s "$W/work/items/pass/report.txt" ] && grep -q "calls=0" "$W/work/items/pass/sys-before.txt" && grep -q "calls=2" "$W/work/items/pass/sys-after.txt" && [ "$(cat "$W/work/items/pass/rc")" = 0 ]'
check "a silent item is ended, says so, and the Windows folder's server is ended after it" \
  '[ -s "$W/work/items/hang/quiet" ] && [ -f "$W/killed" ] && grep -q "^wt: 2/5 hang rc=.*ended after [0-9]* s of silence" "$W/loop.txt"'
check "an item whose output passes the size cap (256 MiB) is ended and says so" \
  '[ "$(cat "$W/work/items/flood/big")" -gt 268435456 ] && [ ! -e "$W/work/items/flood/quiet" ] && grep -q "^wt: 4/5 flood rc=.*ended at [0-9]* bytes of output" "$W/loop.txt"'
check "the whole set (-) is one winetest call with winetest's contact address" '[ "$(cat "$W/work/items/-/rc")" = 0 ] && grep -q "^wt: 5/5 - rc=0" "$W/loop.txt"'
rows "$W/work" >"$W/rows.tsv"
check "the loop's folder as rows: passed with its new call, the silent unit timed out, the flooding one cut, the item without a report" \
  '[ "$(cut -f1,2,12 "$W/rows.tsv" | tail -n +2)" = "$(printf "all:unit\tpassed\t-\nflood:unit\tcut\t-\nhang:unit\ttimeout\t-\nnoreport\tnoreport\t-\npass:unit\tpassed\tenosys io_uring_setup (+2)")" ] && grep -q "the loop ended it at [0-9]* bytes of output" "$W/rows.tsv"'
loop
check "a second run skips every finished item" '[ "$(wc -l <"$W/calls")" = 5 ] && grep -q "^wt: done: 0 item(s) now, 5 in the list" "$W/loop.txt"'
rm "$W/work/items/pass/rc"
loop
check "an item without rc runs again, alone" '[ "$(wc -l <"$W/calls")" = 6 ] && [ "$(tail -n 1 "$W/calls")" = pass ]'
# A TERM while an item runs: its launcher and watchdog end by PID, the server's end runs, the item keeps no rc.
mkdir -p "$W/work2"
printf 'hang\n' >"$W/work2/list.txt"
rm -f "$W/hang.pid"
WT_WINE="$BB sh $W/wine" WT_KILL="$BB touch $W/killed2" WT_SYSCALLS="$W/syscalls" "$BB" sh $H/wt-loop.sh "$W/work2" /x/winetest64.exe bitsos 600 >"$W/loop2.txt" 2>&1 &
lp=$!
for _ in $(seq 100); do [ -s "$W/hang.pid" ] && break; sleep 0.1; done
kill -TERM $lp
wait $lp; rc=$?
# The killed launcher is reaped by init once the loop is gone: a moment's grace before it counts as left behind.
gone() { for _ in $(seq 20); do kill -0 "$1" 2>/dev/null || return 0; sleep 0.1; done; return 1; }
check "a TERM in the middle of an item: exit 143, its launcher gone, the server ended, the item left to run again" \
  '[ $rc = 143 ] && [ -s "$W/hang.pid" ] && gone "$(cat "$W/hang.pid")" && [ -f "$W/killed2" ] && [ ! -e "$W/work2/items/hang/rc" ] && grep -q "^wt: stopped by a signal in item hang" "$W/loop2.txt"'

# (3) The halves' drivers parse (the byte code goes to the run folder, not into the tree).
for x in cachyos.sh v2.sh; do
  check "$x parses (bash -n)" 'bash -n "$H/$x" 2>"$RUN_DIR/parse-$x.txt"'
done
check "wt_v2.py compiles" 'python3 -I -c "import py_compile, sys; py_compile.compile(sys.argv[1], cfile=sys.argv[2], doraise=True)" "$H/wt_v2.py" "$RUN_DIR/wt_v2.pyc" 2>"$RUN_DIR/parse-wt_v2.txt"'

if [ $fails != 0 ]; then echo "RED: $fails check(s) failed (run folder $RUN_DIR)"; exit 1; fi
echo "GREEN: the winetest comparison's parser, comparer and loop"

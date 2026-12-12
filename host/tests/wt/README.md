# WT: winetest on CachyOS and on V2 (step 57a)

Wine's own conformance tests (winetest, built by WineHQ) run with the same Wine on both sides: the staged tree
`/var/tmp/claude-v2/stage/wine` (CachyOS's signed `wine` package, 11.22-1.1 today) on CachyOS, the same tree in
`\BITSOS2\wine\` on V2 in QEMU, both through the same launcher (`user/ports/wine-launcher/bitsos/wine --console`) and
the same loop. Every unit that passed in each CachyOS run and fails, crashes, times out or leaves no report on V2 is a
gap in V2's Linux ABI: a row for the next waves (plan/spec/windows-raeume.md, section 4g).

## Files

| file | what it is |
|---|---|
| `wt-loop.sh` | the loop both sides run under BusyBox's sh: winetest once per item (module, `module:unit`, or `-` for the whole set), snapshots of `/proc/bitsos/syscalls` around each item, silence ends an item, resumable |
| `cachyos.sh` | the CachyOS half: a throwaway Windows folder under OUT, Wine in a box with a private `/dev` (only `/dev/ntsync`), the host read-only but for OUT/fake, its own PID namespace, no display |
| `v2.sh`, `wt_v2.py` | the V2 half: image with the Wine tree and a 4095 MB data volume, QEMU, MCP (uid 1000), root's part typed at the console shell over QMP, winetest over HTTP from 10.0.2.2 |
| `wt_rows.py` | a winetest report (or a loop's work folder) as one row per unit |
| `wt_compare.py` | the rows of both sides as the gap table, causes counted, the most common first |
| `10-compare.sh` | gate scenario: parser, comparer and loop on recorded fixtures (seconds) |
| `20-cachyos-standin.sh` | fullrun scenario: `cachyos.sh` end to end with the real Wine and `standin/winetest-standin.c`, its box and a stop by TERM |
| `30-v2-standin.sh` | fullrun scenario: `v2.sh` end to end in QEMU with the stand-in, beside `cachyos.sh` on the same items, then `wt_compare.py` |
| `standin/` | a stand-in for winetest.exe (mingw-w64), so the runners can run before winetest is downloaded |
| `fixtures/` | recorded reports and work folders (below) |

The helpers are Python like their neighbours (`pk_*_check.py`, `wn_window.py`): reading a foreign tool's text report
on the build host, nothing of it ships in BitsOS. Every script that reads downloaded data runs as `python3 -I`.

## Where winetest comes from (open: waits for Georg)

Georg (28.11.2026) named WineHQ's build server test.winehq.org and "the build matching Wine 11.0". Neither exists:

- test.winehq.org offers no winetest.exe: `/builds/` is an empty listing, `winetest-latest.exe` and
  `winetest64-latest.exe` there answer 404 (checked 01.12.2026). Its results page links the download to WineHQ's own
  GitLab instead: `https://gitlab.winehq.org/wine/wine/-/jobs/artifacts/master/raw/winetest64.exe?job=build-daily-winetest`
  and `.../winetest.exe?job=build-daily-winetest` (the latest daily build of master, wine-11.23 and newer).
- BitsOS stages Wine 11.22, not 11.0. The tag pipelines of wine-11.0 and wine-11.22 build no winetest; the master
  pipeline of 11.22's commit did, but its artifacts have expired.

So nothing was downloaded in wave 63. With Georg's yes to the GitLab link (a master build a few commits newer than
the staged Wine: units that test newer behaviour fail on both sides and drop out of the comparison), the steps are:

1. Each file into its own new empty folder: `mkdir target/wt/dl64 && curl -fL -o target/wt/dl64/winetest64.exe <link>`
   (and `dl32` for `winetest.exe`). Write down the job id the link redirects to (`curl -sI`), the size, the sha256
   and the build id winetest prints (`--version`). WineHQ publishes no digest for the artifact (GitLab's job API
   answers 401 without a login; the artifact's HEAD names only its size: 87,913,888 bytes for winetest64.exe of job
   330289 on 01.12.2026), so the sha256 got is recorded as got. Licence: LGPL 2.1 or later (Wine and its tests).
2. Nothing in the download is run but winetest.exe itself, and only under Wine in cachyos.sh's throwaway folder and on V2.

Record of a download (fill in when it happens): source URL, job id, version (build id), size, sha256, date.

## Running it (the desk)

```sh
D=target/wt; X=$D/dl64/winetest64.exe
printf -- '-\n' >$D/all.txt
bash host/tests/wt/cachyos.sh $X $D/c64a $D/all.txt              # run a: the whole set in one winetest call
tail -n +2 $D/c64a/rows.tsv | cut -f1 | cut -d: -f1 | uniq >$D/modules.txt
bash host/tests/wt/cachyos.sh $X $D/c64b $D/modules.txt          # run b: one call per module, as V2 runs it
bash host/tests/wt/v2.sh $X $D/v64 $D/modules.txt wt-v64          # V2 in QEMU, resumable (the image is kept)
python3 -I host/tests/wt/wt_compare.py --cachyos $D/c64a/rows.tsv --cachyos $D/c64b/rows.tsv --v2 $D/v64/rows.tsv --out $D/cmp64
awk -F'\t' '$2 == "gap" { print $1 }' $D/cmp64/units.tsv >$D/gaps64.txt
bash host/tests/wt/v2.sh $X $D/v64alone $D/gaps64.txt wt-v64alone # each gap alone: its own syscall counts
python3 -I host/tests/wt/wt_compare.py --cachyos $D/c64a/rows.tsv --cachyos $D/c64b/rows.tsv --v2 $D/v64/rows.tsv \
  --alone $D/v64alone/rows.tsv --out $D/cmp64                      # gaps.md: the table for section 4g
```

The same with `dl32/winetest.exe` (the i386 tests under WoW64) gives the second table. Before each QEMU run v2.sh
waits until 6 GB are available. `--quiet` is not used: the loop ends a silent item itself after `QUIET_S`
(host/tests/lib-wait.bash), and wt_v2.py stops when nothing on V2 grew for twice that.

## Checked with the stand-in

`30-v2-standin.sh` runs `v2.sh` and `cachyos.sh` on the stand-in's four units, one item each, and compares them: the
rows are equal (passed, failed, crashed 0xc0000005, passed), the snapshots around each item filled, no gap.
`20-cachyos-standin.sh` and `30-v2-standin.sh` build the stand-in (`x86_64-w64-mingw32-gcc ... -lws2_32`).

## winetest's arguments

Checked against `programs/winetest/main.c` of Wine 11.22 (the source lane WF unpacked in wave 63; the usage text is
its `usage()`): `-c` console mode, no GUI; `-t TAG` the report's tag (`[-.0-9a-zA-Z]`); `-o FILE` "put report into
FILE, do not submit": winetest sends a report only when it has neither `-o` nor a test name, so the loop's line never
submits. `-n` would exclude the named tests and `-q` silences all output, so neither belongs on it. A test name
(module or `module:unit`) runs at once; without one (the item `-`) winetest refuses to run noninteractive unless it has
a contact address, so the loop gives it `-m none@invalid` (a reserved name, RFC 2606, written only into the local
report's `Submitter=` line). winetest ends a unit after 120 s by itself (`-w`, code 258).

## What is not checked yet

- winetest checks two things before it runs anything: a window can be made ("Unable to create a window, the display
  driver is not working") and the window station is visible ("Tests must be run on a visible desktop"). Both sides
  run Wine without a display (`--console`: no window driver); the stand-in does not make these checks. The first real
  run shows whether Wine passes them there: if not, every item is a `noreport` row with winetest's own message.
- The counters in `/proc/bitsos/syscalls` are machine-wide: an item runs alone, but init and the services count into
  them too. Only calls V2 does not answer at all are counted (ENOSYS, an ioctl's ENOTTY, a socket option's
  ENOPROTOOPT); a wrong answer shows only in the unit's log. The Wine ktest's `ACCEPTED` list (Linux's own answers)
  is read from `crates/userland/src/ktests/wine.rs`, one list for both.

## Fixtures

`fixtures/cachyos-a.report` is cut from a real report WineHQ published:
`https://test.winehq.org/data/23d161d8c6b7b26ffa23666956bace3adc677976/linux_gitlab-debian-wow64/report`
(wine-11.23-33-g23d161d8c6b, Debian, WoW64): its header and 13 unit blocks with their lines unchanged, the long
`conhost.exe:tty` block shortened to its first 8 lines and its summary and done lines. The others are edits of it
that give each verdict: `cachyos-b.report` (crypt_md5 failed once: flaky), `v2/` (one item per module: a failure, a
crash with 0xc0000005, winetest's timeout 258, a unit cut off by the loop's silence end, a skip, an item without a
report, syscall snapshots with ACCEPTED's rseq and new gaps), `v2-alone/` (three gap units alone, one passes). The
crash and timeout lines follow those of the report of `linux_newtb-debian11b-wow64` of the same build.
`expected-units.tsv` and `expected-gaps.tsv` are what `10-compare.sh` wants.

`fixtures/cachyos-a.summary.txt` holds the lines of the same report's `summary.txt` (WineHQ's own count:
`https://test.winehq.org/data/23d161d8c6b7b26ffa23666956bace3adc677976/linux_gitlab-debian-wow64/summary.txt`, its
header and the 13 units' lines unchanged); `10-compare.sh` holds `wt_rows.py`'s verdicts and counts against them.

`wt_rows.py` against WineHQ's whole `summary.txt` of both reports (outside the repo, 01.12.2026): 1760 of 1761 unit
verdicts agree. The one other is a known difference: `ntoskrnl.exe:ntoskrnl` (newtb-debian11b-wow64), where WineHQ
counts one failure while the unit's report has no failure line, every summary line of its five processes says 0
failures and the exit code is 0. WineHQ's rule for that failure is not in the report, so `wt_rows.py` cannot follow
it: here the unit passes. Should such a unit pass on CachyOS and fail on V2, it is a gap like any other.

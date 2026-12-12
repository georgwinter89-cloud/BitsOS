# Mini-PC runs (Georg 30.10.: programs are tested only on the Mini-PC; TS-1: every test has a run)

The desk runs these against the real machine over MCP (TLS, the arguments of `host/mcp/mcp-call.mjs`); no gate starts
them. Rule: `plan/CONTRACTS.md` section 4. The kernel must be one with ktests: the lean stick kernel has none, Reload first.
No script here imitates Georg's operation (Georg 17.11.: what can be seen on the screen he tests in daily use); a program's
window, picture and clicks are his checks in the guides, the scripts check only what he cannot see.

| Script | Run | What |
|---|---|---|
| `desktop.sh <host[:port]> --tls auto --token-file F [--generation N] [--record]` | `desktop` | every test, the desktop running. Sets `kernel.loglevel` to info and back to the value `settings_get` gave. Screen tests show as skip |
| `bare.sh <host[:port]> --tls auto --token-file F [--generation N] [--record]` | `bare` | dp., in., the screen tools with the desktop stopped: `bitscomp ctl quit`, a look that nothing holds /dev/fb* or /dev/input/event*, afterwards `bitscomp` typed into the console shell (red if it does not come back); no reboot, no setting on the stick. Log level as above. In a boot without the desktop (no graphics chip up) nothing is stopped or started |
| `data-move.sh <host[:port]> --tls auto --token-file F` | | NV-2p: the stick's data.img contents to the new /data on the SSD, once, after Georg's bitsdisk (plan/guides/nvme-datenbereich.md); plan/spec/storage.md §5.4 |
| `blk0.sh <host[:port]> --tls auto --token-file F [--label idle\|x4] [--state BL-0]` | | BL-0: the read-path numbers of plan/guides/blk0.md (blkbench seq, rand QD1/x32, small, mmap; CPU per `blk:` thread, lock waits, copy and in-flight counters) and the table row; refuses unless /data is the Lexar partition; needs a kernel with ktests (its cold step is ktest fs.drop_caches.all until MCP gets a root path to /proc/sys/vm/drop_caches). `blk0.sh --proof` runs it against a QEMU guest of lane BL (no numbers); plan/guides/read-path-measurements.md |
| `gpu-start.sh <host[:port]> --tls <key store> --token-file F` | | GS-1: after a start of the Mini-PC, the table from the kernel's graphics start to the desktop's first picture (bitscomp `ctl boot`, `/proc/bitsos/boot` marks, events at loglevel info) and that it draws with GLES; reads only. The Gaming-PC has no desktop until its GPU driver exists |
| `user-start.sh <host[:port]> --tls auto --token-file F` | | WZ (build rule 11): the big foreign programs' `--check` (Brave, LibreOffice, Wine, Steam, vkQuake) as uid 1000 without a screen: exit code, stderr and the lines their guides name (`uid-foreign.txt`). The same checker as QEMU's `ab/40-user-start` (`host/tests/ab/user_start.py`); a red line names the program and what it said |
| `update.sh <host[:port]> <release dir> --tls auto --token-file F [--back]` | | UPD-4: after Georg's update with parts and the restart: the slot's FILES, every part bound at `/boot/BITSOS2/<name>`, `\BITSOS2\bin` and a file of each tree as the release has them; `--back` after "Zurück": nothing bound (Mini-PC and Gaming-PC) |
| `commit-time.sh <host[:port]> --tls auto --token-file F` | | vs/80's commit budget on the machine (Georg 28.11.2026; QEMU's vs/80 checks only that the commits are right): 4 MiB into /data with fsync as uid 1000, alone and beside a Background reader of the stick's biggest file; red when `bitsvol.commit.slow` grows (timing.rs: 1 s plus the carried bytes at 1 MiB/s) or no commit carried the write. No setting changed, nothing on the screen |
| `wl-check.sh <host[:port]> <id> --installer PATH --tls auto --token-file F` | | step 57c: one program of plan/spec/windows-programme.md (only with Georg's yes there) installed and used by its scripted check as uid 1000 through Wine (host/tests/wl/wl_check.py, its stand-in test is wl/30-list); the installer pushed to the machine first, never a download; one line in host/tests/wl/results.txt. What an installer put into Wine's C: stays |
| `wine-parts.sh <host[:port]> --tls auto --token-file F` | | step 57b (wave 63): Wine's parts on the machine (host/tests/wn/wn_parts.py): Direct3D 11 through DXVK (64- and 32-bit) and Direct3D 12 through vkd3d-proton on its GPU, Gecko drawing HTML, a .NET program on wine-mono; probes built here with mingw-w64 (host/tests/wn/tools/parts-probe.c), written to /data/home/1000/wn50 and removed. The Direct3D lines wait for Vulkan reaching Wine (Georg's question); plan/guides/wine.md step 2b |
| `reboot-quiet.sh <host[:port]> --restart-now --tls auto --token-file F` | | rb/60's quiet storage stop on the machine (Georg 28.11.2026). **Restarts the Mini-PC**: only with Georg's OK while he sits at it, said with `--restart-now` (without it nothing is asked). Needs CONFIG.TXT's `mirror=<this machine>:<port>` (Georg's key) and V1's listener: the stop's lines come only over the mirror. Log level info for the restart, then back (ktests.py's helpers). Green: `block shutdown.done why=mcp-reboot quiet=true` within `budget_ms`, and the machine answers again |

`ran.txt` is what `cargo xtask test`'s ledger counts for the tests only this machine can run (classes Program, Hardware,
Picture, WithGeorg): `--record` adds a round's passes. A test without a record, or one older than 30 days, is the line
"stale" in the gate's report, not red. `Picture` and `WithGeorg` stay out of these scripts: they are refused unless CONFIG
has `ktest_picture=on` (when GX-D9 is lifted) or `ktest_georg=on` (Georg listens to the tone, his headset is plugged in),
and both scripts refuse such a CONFIG; such a round is by hand: `ktest {"filter":"gx.flip.,gx.mode.roundtrip,sn.dpaudio.,sn.usb.capture"}`.

`selftest.py` (a step of `cargo xtask test`) runs these scripts against a stand-in for the machine: the machine put back after
a red run, the judgement, the record file, user_start.py's verdicts (uid 0, a wrong exit code, a missing line, a refusal on stderr),
data_move.py's comparison, and commit_time.py's and reboot_quiet.py's verdicts and refusals (no restart without `--restart-now`). Not the machine itself: the real stop and start of the desktop are checked
in the first round on the machine.

Program trees carry their own list of files, `PKGLIST.TXT`, written with the tree (`V2_STICK_TREES`, `cargo xtask image`):
copy the tree from such an image, and the tree's tests compare the stick with that list. A tree copied any other way (a stage folder, a
stick older than this rule) has none and its tests FAIL: `/boot/BITSOS2/brave/PKGLIST.TXT` missing means Brave was left out of the last copy.
Over the network, from the Mini-PC's point of view only what changed goes (`--dry-run` first):
`V2_STICK_TREES=brave cargo xtask image --name brave-tree`, then
`node host/mcp/push.mjs <ip> --tree target/xtask/esp-brave-tree/BITSOS2/brave --bind <this PC's address> --token-file <F>`.

The QEMU scripts that booted program trees (Georg's rule took them out of every run) were deleted by TS-1, not ported:
they lived on what only QEMU gives (QMP keys, the WAV file of the sound, a host reference picture). What a person checks
on the Mini-PC stays in the check lists:

| Deleted | Check list |
|---|---|
| `ac/10-actions.sh` | `plan/guides/minipc-brave-actions.md` |
| `br/10-start.sh` | `plan/guides/brave.md` |
| `br/40-download.sh` | `plan/guides/brave.md` |
| `br/50-sandbox.sh` | `plan/guides/brave.md` |

What covers the same ground in a Mini-PC run: only the level below. `ul.pkg.brave*` prove the tree and its
libraries, `ul.pkg.libreoffice*` also a headless conversion. Brave starting, its download and its sandbox (BR-3, BR-7, BR-6b),
the actions (AC-3) have no scripted run now, only these lists.

Stay where they were: `ul.pkg.stick` (ninja, no tree), the build-host checks `lo/05-stage.sh`, `br/20-launcher.sh`,
`br/25-stage.sh`, `br/30-bench.sh`, `fs/31-fat-cold.sh` (a stand-in file in QEMU, no program).
Xwayland and Mesa count as the desktop's own pieces and stay with WY's scenarios.

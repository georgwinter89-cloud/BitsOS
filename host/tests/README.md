# Scenario tests (`host/tests/`)

`cargo xtask fullrun` runs host tests, the forbid-unsafe gate, all ktests, `cargo xtask deps`, and then every
scenario script found here. Scripts are how a lane proves a QEMU-level behaviour that a host test or a ktest cannot.
`cargo xtask test` (the gate) runs the scripts that test classes name, see "Scenario boots and the ledger" below.
`cargo xtask scenario <folder>/<script>` runs one script with this environment, the way to repeat one by hand.

## Who owns what

- `host/tests/<lane>/` belongs to that lane, the folder name is the lane code in lower case (`bt`, `mm`, `fs`, ...;
  the table is in `V2-LANES.md` section 6). A lane edits only its own folder.
- `xtask fullrun*` (the runner itself) and this README belong to the desk. Changes to the convention are change
  requests to the desk.

## The convention

- A scenario is a bash script `host/tests/<lane>/<name>.sh`. Exit status 0 = pass, anything else = fail.
  Print what happens; everything the script writes to stdout/stderr goes to `<RUN_DIR>/output.log`. A script
  that empties `RUN_DIR` unlinks that file; xtask still reads it through its own handle (the skip check) and puts
  it back when the script ends.
- Scripts of one lane folder run one after the other, in file name order (use `10-boot.sh`, `20-net.sh` to order
  them). The gate's part B and `fullrun` start the folders' scripts beside the ktest boots through one scheduler, as
  the host's vCPUs and memory allow (each script by its `# vcpus:` and `# mem:` marks). A script must not depend on
  another lane's script.
- Environment the runner sets:

  | Variable | Value |
  |---|---|
  | `BITSOS_ROOT` | the repo (worktree) root, also the working directory |
  | `BITSOS_LANE` | the folder's lane code (so `cargo xtask qemu` inside the script uses that lane's names and ports) |
  | `BITSOS_PORT_LO`, `BITSOS_PORT_HI` | the lane's port range; use only ports in it |
  | `BITSOS_RUN_DIR` | `<root>/target/xtask/runs/<lane>-<script>`, created fresh; put logs and scratch files here |
  | `BITSOS_KTEST_RUN` | `<folder>/<script>`: `xtask image` writes it as CONFIG `ktest_run=`, unless the script's own config names one. A script that shares another's tests exports its name (several with commas) |

- Per-script timeout: 1200 s by default (`--script-timeout SECS`). On a timeout the script's process group is killed.
- `--quick` (the "done" criterion of a lane item) skips scripts that carry `# slow` among their marks (below).
  Mark scripts that take more than about a minute.
- Use `cargo xtask image` / `cargo xtask qemu --name <unique>` (names must be unique per script, e.g. the script
  name) so parallel scripts do not share an image. QEMU is always started through `xtask qemu`, which refuses host
  disks, passthrough and ports outside the lane's range; never call `qemu-system-x86_64` directly from a script.
- A script that boots a program tree (Brave, LibreOffice, ...) carries `# minipc: <where its checks run now>`
  among its marks and no run starts it (Georg 30.10., CONTRACTS section 4); `host/tests/minipc/` holds the desk's
  scripts against the real Mini-PC and is no lane folder.
- Scripts never touch the stick, a block device, the Mini-PC or another lane's folder.

## Reaching a QEMU guest over MCP (wave 65)

- MCP is bitsmcp with mutual TLS only. A scenario sources `host/tests/lib/mcp.bash` after its `cd` and builds its image
  with `mcp_image` (`cargo xtask image --test-pairing`): the build tree's test key comes paired and confirmed, with
  full access on /data, so nothing is typed. `BITSOS_MCP_STORE` (exported) is that key store for host/mcp's tools.
- Python clients use `host/tests/lib/mcp_tls.py`: `mcp_tls.Qemu(host, port, timeout=N)` in place of
  `http.client.HTTPConnection` (it waits for the grant after a start). /data on an NVMe window: `mcp_grant_window`.
- `mcp/95-access.sh` keeps the real way (pairing and grant at the keyboard) with an image made without the flag.
- What a client WITHOUT full access may not do: the image's second key (`BITSOS_MCP_STORE_UNGRANTED`,
  `mcp_tls.ungranted_store()`), paired but neither confirmed nor granted (W65-1).
- No /data, or a stick whose data.img the kernel makes itself: `mcp_keyboard_pair` / `mcp_keyboard_grant` answer the
  console dialog by QMP keys (USB keyboard, `-qmp`, no `mcp_confirmer=test`) at each start (W65-3).
- A boot without user space (`ktest_init=off`) has no MCP: read the serial line (and QEMU's screendump).

## Scenario boots and the ledger (TS-1, Georg 30.10.: no skipped tests)

- A ktest cannot skip. Its class says up front which run it belongs to (`crates/ktest/src/lib.rs`); inside its run a
  test that cannot work is FAIL. A test of another run prints `KTEST skip <name>: class <class> belongs to another run`.
- `Run("nv/10-nvme")` is a test only that boot can run: the script supplies its device or CONFIG line. `RunHw("...")`
  is the same under QEMU and runs on the Mini-PC too. The plain boot prints them, the gate runs the scripts they name.
- A boot whose CONFIG makes one test of its filter meaningless takes it out by name: `ktest=nv.,-nv.irq;ktest_poll=nvme`.
- The gate's ledger counts `KTEST ok` lines of every boot (and of every `*.log`/`*.txt` in the run folder) and is red
  for a test that ran nowhere. A test that ends the boot or answers over MCP prints no such line on the serial port: its
  script, after checking the result, writes `KTEST ok <name> (checked by this script)` into `$BITSOS_RUN_DIR/ledger.txt`.
- `# helper` among the marks: not a scenario, other scripts call it with arguments; no run starts it.
- A scenario of user space only, which no ktest class can name, is in `ALWAYS_IN_GATE` (host/xtask/src/suite.rs), and
  so are the scripts Georg's list of 26.11.2026 puts into the gate (plan/notes/skripte-142.md).
- A scenario never skips: a line of its output that starts with `SKIP`/`SKIPPED` or says `(SKIPPED` makes it red in
  every run xtask starts it in (gate, fullrun, `cargo xtask scenario`), even with exit code 0 (`ledger::skip_line`).
  A new script says a missing tool or stage as `echo "RED: <what> missing (install <package>)"; exit 1`.
- Host tests (`cargo test`) never skip either: a missing tool, fixture, header or tree is a failure that names it
  and what to install. A host test that only a scenario can feed (a screendump, a pool image) is `#[ignore]` with
  one line next to it saying why and which scenario runs it.
- The gate step "build rules" (part A and `cargo xtask precheck`) holds new code to this: a new `#[ignore]` whose test
  no script here names, and a new script line that prints `SKIP`, are red before any run (`host/xtask/src/buildlint`;
  its few allowed cases with their reasons in `build-rules-allow.txt`).

## Interim runs (`cargo xtask test --interim`, Georg 13.11.)

- `host/tests/stable.txt` lists the tests that were never red in any kept log and green in at least 20 of them, one
  per line with its kind: `host:<crate>::<target source>::<test path>`, `ktest:<name>`, `scenario:<folder>/<script>`,
  `step:<gate step>`. `cargo xtask stable-list [--min-green N] [--logs DIR]... [--cache F] [--dry-run]` makes it from
  the logs below `/var/tmp/claude-v2` and `$HOME/BitsOS/V2/target` and those its cache remembers (a run folder is
  overwritten by the next run); never edit it by hand. A ktest that needs another group's tests earlier in its boot
  (`history.rs` `NEEDS_EARLIER`) keeps that group out of the list. A test that turns red once drops out at the
  next regeneration; the desk regenerates after each integrator full run and commits the list.
- `cargo xtask test --interim` is the gate without them: host tests by `--exact --skip` per cargo run, ktests by the
  boot filter (`-name`; a boot whose filter has nothing else is not started), listed gate steps and the listed script
  `rb/20-reload` not started. Every build and the warnings check still run. A script a test of the boot names always
  runs; a ktest whose class names a script is listed only together with that script.
- Its summary line starts with `INTERIM` and says how many tests it left out; its ledger counts every other test as
  strictly as the full gate. It never replaces the integrator's full run: `cargo xtask test` (and `fullrun`) never read
  the list and run everything (Georg 30.10.: no test is skipped in the full run).

## Marks (the script's own lines about itself)

A script's marks are the `#` lines of its leading comment block: the lines before the first one that is neither empty
nor a comment (`host/xtask/src/testreg/marks.rs` is their one reader; until wave 59 only the first five lines counted,
and the wider window changed no mark of the tree; the tree now has 107 `slow`, 11 `time-limit`, 5 `helper`, 1 `minipc`).

| Mark | Meaning |
|---|---|
| `# slow` | `fullrun --quick` leaves it out; mark scripts that take more than about a minute |
| `# helper` | not a scenario: other scripts call it with arguments |
| `# minipc: <where its checks run now>` | boots a program tree; no QEMU run starts it |
| `# time-limit: <seconds>` | a longer limit than the default 1200 s (it never shortens one) |
| `# proves: <one line>` | what the script proves; every scenario has one, and the register's lint is red for a new script without it |
| `# run: <fixed run>` | the run the script belongs to, as the register derives it (below); every scenario with a run says it, and a mark that says another is red |
| `# vcpus: <n>` | the most vCPUs its guests have at one time (`0`: it starts no guest); the scheduler needs it, and a script without it is red in part B, `fullrun`, a several-script `xtask scenario` and the register's lint |
| `# mem: <n>G`, `# mem: <n>M` or `# mem: 0` | the most guest memory it holds at one time (`0` with `# vcpus: 0` only); needed as `# vcpus:` is |
| `# judges-time` | it judges a wall-clock bound (the quiet phase of the gate looks for these) |

A mark whose value does not read (`# vcpus: many`) is reported and red in the register's lint. `# slow` and
`# helper` are their whole word or the word and a colon (`# helper: 40-crash.sh`): prose such as `# helper script for`
or `# slowly` is no mark.

## The test register and the result records (wave 59)

- Every test has one identity: `host:<crate>::<target source>::<test path>` (a doc test: `host:<library>::doc:<file>::<item
  (line N)>`), `ktest:<name>`, `scenario:<folder>/<script>`, `step:<gate step>`, the form `stable.txt` uses.
- `cargo xtask tests list` makes the register from the sources and the gate's own `cargo test` steps (their `-- --list`,
  which builds every test binary they build; the listings stay in `target/xtask/register/`): per test its kind, area
  (ktest name word, folder, crate), owner lane (`testreg/owner.rs`, one table onto `util.rs`'s lane codes; an area in no
  row has no owner, said), fixed runs, vCPUs and memory, whether it judges time, and its proves line. A table on stdout,
  JSON lines in `target/xtask/register.jsonl`, and the counts per kind, step, class and run. Never edited by hand.
- Fixed runs: `gate` (`cargo xtask test`), `fullrun` (the full run on main; it runs the gate's tests too),
  `minipc-desktop` and `minipc-bare` (`host/tests/minipc/desktop.sh`, `bare.sh`), `minipc-hand` (a Mini-PC round by
  hand: `Picture` and `WithGeorg`, and the desk's other scripts there), `gamingpc` (the Gaming-PC's remote round). A
  ktest's runs follow its class (`testreg/runs.rs`, checked against `ktest::Class` and the ledger); a scenario named
  by a class or in `ALWAYS_IN_GATE` runs in the gate, a script a gate step runs in both, every other in `fullrun`; a host
  test of a gate step in the gate, an `#[ignore]` one where the scenarios that name it run.
- A proves line: a script's `# proves:` mark, a ktest's or host test's first line of the doc comment on its function
  (a ktest whose function a macro makes: `// proves: <line>` right above the call), a doc test's first line of its doc
  block, a step's row in `host/xtask/src/suite/host_steps.rs`. A doc line `/// Judges time: <why>` marks a Rust test
  that judges a wall-clock bound.
- The gate step `test register` is red for a test in no fixed run (a package with `#[test]` lines no gate step runs
  counts too) and for a test with no proves line, a mark that does not read or contradicts the derived run, a
  ktest name registered twice, and a test a step's listing names that the register cannot name. The tests that had none when the register came are rows of
  `host/tests/register-baseline.txt` (`noproves <id>`, `norun <id>`, `norun package:<name>`), made by
  `cargo xtask tests baseline`. The file only shrinks: a row the file did not have at the merge base with main is red,
  and so is a row no test needs any more (`cargo xtask tests baseline` takes those out and never adds one).
- Every run of tests (`xtask test`, `--interim`, `fullrun`, `xtask ktest`, `xtask scenario`) appends one JSON line per
  test to `target/xtask/results/<run>.jsonl` (`<run>`: its start in UTC, its kind and its pid): identity, `pass`, `fail` or `ignored`, seconds (a host test's own with
  the nightly's `--report-time`, else its binary's, marked `"secs_of":"binary"`), the gate step and the boot, the commit,
  the run kind, the lane, the vCPUs and memory of its boot, and the host's load at its end. The first line names the
  run. A scenario's children (`xtask image`, `xtask qemu`, `xtask ktest`) join it through `BITSOS_RESULTS` and
  `BITSOS_RESULTS_SCENARIO` and add their boots' tests and their image and guest seconds. A record that cannot be
  written is a warning; it never turns a test red. Nothing prunes the run files: every run adds one to this tree's
  `target/xtask/results/` (a gate's is about 10 000 lines, a few MB); when old ones go is the desk's rule.
- The gate log prints per step its host load (`xtask: step <name>: <N> s (host load a b c)`) and per scenario script
  `scenario time: <folder>/<script>: start +<s> s, <s> s, image <s> s, guest <s> s` when it ends.
- Views from the records of many runs: `cargo xtask tests slow` (median and p90, the 20 slowest), `tests boots` (tests
  that ran in several boots of one run), `tests alone` (per test red in a gate against green alone); each reads
  `target/xtask/results` or the folders `--results DIR` names (repeatable; the desk keeps the history).

## Known reds (`cargo xtask reds`, wave 59)

- `plan/KNOWN-REDS.md` is a table of records, one row per known red: the test's identity, a pattern its message
  contains (`*` for any text), its class, owner lane, first and last seen, counts, due wave and state. Its rules (rule
  C1, the counts, the states) stand above the table; the tool rewrites only the table and its `Counted through:` line.
- Every red record carries its message (`"message"`, cut to 2 KB): a ktest's FAIL, note or skip text, a host test's
  panic message from its captured output, a scenario's last RED or FAIL lines of its log and its verdict, a step's
  error. A message is what the test printed: paths of this host and whatever else a test writes, so the run files
  stay under `target/` and are never committed (the results folders the desk keeps lie outside the repo).
- `cargo xtask reds <gate run> --wave N [--results DIR]... [--base REV]` (a run id or its file) lists every red of the
  run, marks collectors (a step whose red tests are listed and whose error says nothing else: a ktest boot step's plain
  `ktest: red`, while a boot that hung, panicked or lost its done line is named after it; a host step's libtest
  failure, while a binary that died by a signal is named after it; the scenario step's list of scripts each red
  itself; a scenario is never one, its script's RED lines do not say which test they mean) and the reds that follow
  from another (the ledger from the boot whose tests it missed, unless its list was cut; a build step from an earlier
  failed build), runs each own red alone 3
  times one after the other (a ktest in its gate boot's conditions, a ktest of a scenario's boot through that
  scenario, a host test through its step's command and `--exact`), and decides by the test's own records in that
  alone run (kind `reds`): green 3 of 3 is a load red, else real. It labels each red with its row, counts every run
  newer than the table's mark into the rows (`--results` folders included), gives a new load red an open row of its
  owner, and prints Georg's table (Test | Meldung | Ursache | was passiert). Its exit is red while one own red is not a
  load red; a row never changes that. A new red that is red alone 3 of 3 gets the lane search: a worktree of its own
  in `target/xtask/reds/bisect` (kept for the next search) tries the merge base, then the tip without each lane's
  merge (`git revert -m 1`); the lane without whose merge the test is green is named, a conflicting revert or a failed
  build is said as such. After a search the command prints the worktree's size and the line that removes it (`git
  worktree remove --force <dir>`): it holds the prebuilt trees and a target folder of its own, and nothing else
  removes it.
- `cargo xtask reds --overdue --json --wave N`: one JSON line per open or regressed row due in wave N or earlier
  (`test`, `class`, `owner`, `due`, `pattern`), for the next wave's KR item.
- The gate step `test register` is red for a row whose test the register does not have.

## Minimal example

```bash
#!/bin/bash
# slow
set -eu
cd "$BITSOS_ROOT"
cargo xtask image --name "$BITSOS_LANE-boot" --config-extra "loglevel=debug"
cargo xtask qemu --name "$BITSOS_LANE-boot" --timeout 60 --serial-log "$BITSOS_RUN_DIR/serial.log" || true
grep -q "BitsOS V2" "$BITSOS_RUN_DIR/serial.log"
```

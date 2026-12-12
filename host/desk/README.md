# The desk's scripts

One set of scripts for what the desk runs each wave: in place of the per-wave copies it kept outside git. Each takes
its wave, worktree or version as arguments; run them with `bash`, except `env.sh`, which is sourced. Nothing
machine-unique is in here: machine addresses and the MCP token's place come from the desk's machine file (keys in
`desk.env.example`, kept at `$HOME/.config/bitsos-desk/desk.env` or where `DESK_CONFIG` names), and the secret scan
stays where it is (`<desk>/desk-secret-scan.py`), never copied into git.

| Script | What it does |
|---|---|
| `. env.sh <wave> <worktree> <lane>` | the environment of a desk run: target folder, lane (checked against `.lane`), jobs (6 unless set), sysroot, `DESK_WAVE`; changes into the worktree |
| `gate.sh <worktree> [A\|B\|both]` | the gate, one at a time through `gate.lock`: A `cargo xtask test-host`, B `cargo xtask test-qemu`, both `cargo xtask test`; no nice, its own systemd user scope with CPU and IO weight 1000 |
| `second-run.sh <gate-commit> <head>` | whether the fixes after the gate changed product code (exit 10: a second full run is due), or only tests, comments, documents or desk tools (exit 0); 2 when it cannot say |
| `fullrun.sh <commit>` | the non-blocking full run on main after a merge: `cargo xtask fullrun` in its own worktree, nice 19, weight 10, never in `gate.lock`; one at a time |
| `release.sh dry\|publish <N> [notes]` | a version for the update page: dry fast-forwards int/gp to main and makes the dry run; publish runs the secret scan, `--publish` and the pushes to werkstatt |
| `worktree.sh <worktree> <lane> <commit> [<branch>]` | a new worktree with `.lane` and the prebuilt trees copied from the integration checkout |
| `build.sh <worktree> <name>` | the release image for a hardware round, kernel stripped |
| `install.sh <machine> <worktree> <name>` | that image onto a machine over MCP, then a reboot (only with Georg at the machine) |
| `mcp.sh <machine> <tool> [json] [timeout_s]` | one MCP call |

`lib.sh` (sourced by every script) and `envlib.sh` (sourced by `lib.sh` and `env.sh`: the checkout, its sysroot and
the run environment) are no commands of their own.

**The desk's alone.** `gate.sh`, `fullrun.sh`, `release.sh` and `install.sh` are run by the desk only, never by a
wave agent: the gate and the full run take the desk's locks and ports, `release.sh publish` publishes and pushes, and
`install.sh` writes onto a real machine and reboots it (only with Georg at it and his yes).

Results: `gate.sh` and `fullrun.sh` write one folder per run, `<results>/<wave>/gate-<part>/` or
`<results>/main-<commit>/fullrun/` (a repeated run gets `-2`, `-3`), with `run.log` (all output), `run.txt` (commit,
command, weights, host load, memory and free disk space at start and end, the target's and the results folder's size
at the end, exit status, the `xtask: step` lines), `logs/` (the logs
of xtask the run wrote, never the whole target folder) and `records/` (the test register's result records). The
results folder is `/daten/claude-v2/results` unless `DESK_RESULTS` names another; the desk folder (`gate.lock`,
`fullrun.lock`, `release/`) is `/var/tmp/claude-v2/desk` unless `DESK_BASE` or `DESK_DIR` names another. The host
tests in `tests/` run every script against a temporary folder this way; none of them touches a machine.

The gate and a full run use the same scenario folders, so the same ports: `fullrun.sh` refuses to start while
`gate.lock` is held, and `gate.sh` refuses while a full run holds `fullrun.lock`. Each takes its own lock first and
only then looks at the other, so of two that start at once at least one refuses. A script writes its PID into the
lock it holds; the run's children (cargo, QEMU) inherit the lock and keep it while they live, as they still hold the
ports. TERM or Ctrl-C stops the run's scope with every process in it, and `run.txt` is still written.

**Disk space.** A run refuses to start below 50 GB free on its worktree's or its results' disk (a lane's target grew
to 33 to 48 GB). No script deletes anything: the desk prunes by hand, and `run.txt` names the sizes. What can go:
the results folders of waves that are merged and released (`<results>/<wave>/`), and the full run's target
(`/daten/claude-v2/fullrun/target`; the next full run builds it again, cold).

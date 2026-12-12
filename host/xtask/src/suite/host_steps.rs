//! The gate's steps as data: the `cargo test` steps (their commands and the packages they test) and every step's
//! name, whether an interim run may leave it out, and what it proves. The gate runs them (suite/gate.rs), the
//! register lists them (testreg), `stable.txt` names them.
use crate::util::cargo;
use std::path::Path;
use std::process::Command;

/// What a `cargo test` step tests.
pub enum Covers {
    /// Every member of the workspace at its folder but these.
    WorkspaceBut(&'static [&'static str]),
    /// Only these packages of the workspace at its folder.
    Packages(&'static [&'static str]),
}

pub struct HostStep {
    pub name: &'static str,
    /// What `run_status` says while it runs.
    pub what: &'static str,
    /// The workspace folder, relative to the repo.
    pub dir: &'static str,
    pub covers: Covers,
    /// The one package of a step whose binaries' paths name no crate (the stable toolchain's `deps/` layout).
    pub one_crate: Option<&'static str>,
    pub mk: fn(&Path) -> Command,
}

impl HostStep {
    /// Whether the step's cargo is the pinned nightly (libtest's unstable options: per-test seconds, the JSON
    /// listing with source lines). A step that drops `RUSTUP_TOOLCHAIN` runs its folder's own toolchain (stable).
    pub fn nightly(&self, root: &Path) -> bool {
        !(self.mk)(root).get_envs().any(|(k, v)| k == "RUSTUP_TOOLCHAIN" && v.is_none())
    }
}

/// INT-W16 (AC-3 CR): the user workspace's host-testable crates (MCP service glue, Brave's actions with the
/// staged Brave headless, settingsd). brave-act's end-to-end test needs the shared Brave stage
/// (stage-v2.sh) and fails without it.
/// INT-W17 (MC-8a/8b/9a CR 2): the MCP service bitsmcp (gate, TLS, pairing, the seccomp probe on the host's kernel;
/// its node interop test fails without node) and the installer bitsinstall.
/// C1: the package manager bitspkg (its settingsd sockets moved to a short folder; red for weeks outside the gate).
/// INT-GM6 (GM-6m CR 3): the music player bitsmusik.
/// INT-PK-B (PK-6f CR 1): the program service bitspkgd (its tests run nowhere else).
/// INT-CL3T (CL-3a CR 1, CL-T CR 3): the assistant (its tests hold a settingsd and a stand-in tools socket)
/// and usys (the peer of a socket: SO_PEERCRED, SO_PEERSEC against the host's kernel). `-p assist` also runs its
/// tests of `assist --mcp` (tests/mcp.rs: a scripted client on a pipe) and of provider kind program
/// (tests/program.rs: helper scripts the tests write, sh needed).
/// SELFOPT-1: the profiler bitsprof (profile.bin, ELF symbols, the report).
/// INT-DB: DB2's access service bitsaccess (its store, queries and the kernel's lines; tested nowhere else).
/// EINS-D: bits against its fake services, and bitstree (PLAN K5's query).
/// gpu-messung: how it reads the kernel's answer line.
/// LW: the drive map of the Windows rooms (laufwerke).
/// W53: init (its services' start rules, Wine's background preparation) and bitsrun (`--windows`: the .exe/.msi
/// commands and refusals); their tests ran nowhere else.
/// W60: the file view's engine (bitsfiles), the shared .desktop reader (desktopentry) and the user side of the
/// kernel's Papierkorb (papierkorb).
/// W63: the stick eject service bitseject (its caller check and target rules; tested nowhere else).
/// W64: the permissions service permd (PM-3: keys to rules, answers kept, removal; tested nowhere else).
/// W68: the shared HTTP client and server (httpc, httpd) with fetch, and the program windows (progwin and its
/// test program progwin-demo).
/// W70 (FZ): the FRITZ!Box service fritzd against its fake box on loopback (openssl makes the certificates; the
/// peer test runs fritzd under `unshare -r`).
pub const USER_PACKAGES: &[&str] = &[
    "mcpreg", "bitsact", "brave-act", "settingsd", "assist", "usys", "bitsmcp", "bitsinstall", "bitspkg", "bitspkgd", "bitsupdate", "reaper",
    "bitsmusik", "bitsprof", "uilist", "bitsaccess", "bits", "bitstree", "gpu-messung", "laufwerke", "init", "bitsrun",
    "bitsfiles", "desktopentry", "papierkorb", "svcevents", "bitseject", "permd", "sudo", "yescrypt", "httpc", "httpd", "fetch",
    "progwin", "progwin-demo", "fritzd",
];

fn host(root: &Path) -> Command {
    let mut c = cargo(root);
    c.args(["test", "--workspace", "--exclude", "kernel"]);
    // Crates with optional fixtures (rtw89's fake chip) fail instead of skipping when this is set.
    c.env("BITSOS_GATE", "1");
    c
}

fn user(root: &Path) -> Command {
    let mut u = cargo(root);
    u.current_dir(root.join("user")).arg("test");
    for p in USER_PACKAGES {
        u.args(["-p", p]);
    }
    u
}

/// DB5a: atspid's own workspace (the bus, the registry and C3 against its fake program, end to end).
fn atspid(root: &Path) -> Command {
    own_workspace(root, "atspid", &["test"])
}

/// Wave 62: portald's own workspace (the session bus and the portal against its fake dialog and test client).
fn portald(root: &Path) -> Command {
    own_workspace(root, "portald", &["test"])
}

/// cargo `args` in user/services/`name`, a workspace of its own with its pinned crates.io set (offline, locked) on
/// user/'s toolchain file (the caller's RUSTUP_TOOLCHAIN goes); the gate's tests and the warnings check share
/// target/`name`-test.
pub fn own_workspace(root: &Path, name: &str, args: &[&str]) -> Command {
    let mut c = Command::new("cargo");
    c.current_dir(root.join("user/services").join(name))
        .env_remove("RUSTUP_TOOLCHAIN")
        .args(args)
        .args(["--offline", "--locked"])
        .env("CARGO_TARGET_DIR", root.join(format!("target/{name}-test")));
    c
}

/// INT-DB: ctxd's own workspace with its tests (DB4's habits, the memory's privacy and crash tests); the warnings
/// check only built them so far.
fn ctxd(root: &Path) -> Command {
    let mut c = cargo(root);
    c.current_dir(root.join("user/services/ctxd")).args(["test", "--offline"]).env("CARGO_TARGET_DIR", root.join("target/ctxd-check"));
    c
}

/// GM-2b: the reaper's stand-in as the image gets it. Only the musl run tests that binary and checks it is static.
fn musl(root: &Path) -> Command {
    let mut u = cargo(root);
    u.current_dir(root.join("user")).args(["test", "-p", "reaper", "--target", "x86_64-unknown-linux-musl"]);
    u
}

/// bitscomp's host tests (its own workspace) against the host's /usr as the Mesa tree it is linked for (build.rs);
/// none of them makes a renderer or draws: the desktop draws only on the GPU (Georg 18.11.).
fn comp(root: &Path) -> Command {
    let mut g = cargo(root);
    g.current_dir(root.join("user/services/bitscomp"))
        .args(["test", "--release", "--offline", "--locked"])
        .env("BITSCOMP_GPU_ROOT", "/usr")
        .env("CARGO_TARGET_DIR", root.join("target/bitscomp"));
    g
}

/// The host's `cargo test` steps in the gate's order.
pub const HOST_STEPS: &[HostStep] = &[
    HostStep { name: "host tests", what: "cargo test (host crates)", dir: ".", covers: Covers::WorkspaceBut(&["kernel"]), one_crate: None, mk: host },
    HostStep { name: "user host tests", what: "cargo test (user crates on the host)", dir: "user", covers: Covers::Packages(USER_PACKAGES), one_crate: None, mk: user },
    HostStep { name: "atspid tests", what: "cargo test (user/services/atspid)", dir: "user/services/atspid", covers: Covers::WorkspaceBut(&[]), one_crate: Some("atspid"), mk: atspid },
    HostStep { name: "portald tests", what: "cargo test (user/services/portald)", dir: "user/services/portald", covers: Covers::WorkspaceBut(&[]), one_crate: Some("portald"), mk: portald },
    HostStep { name: "ctxd tests", what: "cargo test (user/services/ctxd)", dir: "user/services/ctxd", covers: Covers::WorkspaceBut(&[]), one_crate: None, mk: ctxd },
    HostStep { name: "reaper (musl)", what: "cargo test -p reaper --target x86_64-unknown-linux-musl", dir: "user", covers: Covers::Packages(&["reaper"]), one_crate: None, mk: musl },
    HostStep { name: "bitscomp tests", what: "cargo test (user/services/bitscomp)", dir: "user/services/bitscomp", covers: Covers::WorkspaceBut(&[]), one_crate: None, mk: comp },
];

/// How a script step starts its script.
pub enum ScriptHow {
    /// `bash <script>` with the repo, its run folder, cargo's target folder and no display (suite/gate.rs
    /// `bash_script`); `clear`: its run folder is emptied first.
    Bash { clear: bool },
    /// `bash <script>` with only the repo and its run folder.
    BashBare,
    /// `python3 -I <script> <run folder>`.
    Python,
}

/// A gate step that runs one host script itself, no QEMU.
pub struct ScriptStep {
    pub name: &'static str,
    /// From the repo.
    pub script: &'static str,
    /// Its run folder below `target/xtask/runs`.
    pub run: &'static str,
    pub how: ScriptHow,
}

/// The script steps in the gate's order.
pub const SCRIPT_STEPS: &[ScriptStep] = &[
    // INT-W28 (GM-1c CR-GM1c-3): the trace tools on the host, no QEMU; the host's render node only sees GET_CAP
    // and INFO; red without one.
    ScriptStep { name: "gm drmtrace tools", script: "host/tests/gm/30-drmtrace-tools.sh", run: "gate-gm30", how: ScriptHow::Bash { clear: true } },
    // GM-2a CR 9: the Steam launcher on a fake tree; a few seconds, no QEMU. 41-steam-stage.sh stays in fullrun: it
    // needs this machine's stage and 1.5 GB of scratch.
    ScriptStep { name: "steam launcher", script: "host/tests/sx/40-steam-launcher.sh", run: "gate-sx40", how: ScriptHow::Bash { clear: false } },
    // DB5a: the accessibility bus in the Brave, LibreOffice and Steam launchers (fake trees and socket), no QEMU.
    ScriptStep { name: "a11y launchers", script: "host/tests/us/90-a11y-launchers.sh", run: "gate-us90", how: ScriptHow::BashBare },
    // Wave 62: the session bus (portald's) in the Brave and Steam launchers and bitsrun's Brave, fake trees, no QEMU.
    ScriptStep { name: "portal launchers", script: "host/tests/us/91-portal-launchers.sh", run: "gate-us91", how: ScriptHow::BashBare },
    // GM-8: the vkQuake launcher on made-up trees, no QEMU, no game (the game itself on the chip is Georg's check:
    // the Mesa tree has no software driver since DECISIONS 18.11.).
    ScriptStep { name: "gm vkquake", script: "host/tests/gm/50-vkquake.sh", run: "gate-gm50", how: ScriptHow::Bash { clear: false } },
    // TS-1: the Mini-PC scripts against a stand-in for the machine: no gate may start them against the real one,
    // and what they promise (the machine put back after a red run) must not wait for the first round to be tried.
    ScriptStep { name: "minipc scripts", script: "host/tests/minipc/selftest.py", run: "gate-minipc", how: ScriptHow::Python },
];

impl ScriptStep {
    /// The scenario (`<folder>/<script>`) a step runs, if its script is one of host/tests' scenario scripts.
    pub fn scenario(&self) -> Option<&'static str> {
        self.script.strip_prefix("host/tests/")?.strip_suffix(".sh")
    }
}

/// A ktest boot of the gate's own table beside the plain and the release boot: the given tests under their
/// conditions, on the debug kernel.
pub struct GateBoot {
    pub name: &'static str,
    pub filters: &'static [&'static str],
    pub net: &'static str,
    pub extra: &'static [&'static str],
    pub config: &'static [&'static str],
}

/// The filtered boots in the gate's order, after the plain boot.
pub const GATE_BOOTS: &[GateBoot] = &[
    // INT-W18b (CP-8 CR-4): the nested-NMI check needs its CONFIG switch, so the plain run skips it. It needs a
    // second CPU only (rb.crash.nmi_nested), so it runs at the default -smp 2 (LO-1 review 30.10.: at -smp 16 OVMF
    // failed to load bitsboot from the USB stick in about 2 of 3 boots, "No bootable option", whatever the image;
    // at -smp 2 every boot of 13 measured loaded it).
    GateBoot { name: "ktest nmi-nested", filters: &["rb.crash.nmi_nested"], net: "none", extra: &[], config: &["rb_nmi_nest=on", "ktest_run=gate/nmi-nested"] },
    // INT-W29 (RB-18 CR-6): the plain boot has no secret in CONFIG, so only a boot with made-up ones proves that the
    // record holds no value and that both reached the kernel first.
    GateBoot {
        name: "ktest config-secret",
        filters: &["kernel.config.secret"],
        net: "virtio",
        extra: &[],
        config: &["token=rb18-fake-token-not-real", "wlan_psk=rb18-fake-psk-not-real", "rb18_expect_blanked=2"],
    },
    // INT-W21 (AB-16 CR): the NMI-backtrace storm against hostile sigreturn/iretq is QemuOnly and wants many CPUs to
    // sample, which the plain run at the default smp does not give.
    GateBoot { name: "ktest nmi-storm", filters: &["ab.signal.nmi_storm"], net: "none", extra: &["-smp", "16"], config: &[] },
    // PC-W31: the kernel-table lock under an unmap with a third CPU serving shootdowns; the plain run's -smp 2 has
    // none.
    GateBoot { name: "ktest paging smp8", filters: &["mm.paging.unmap_4g_under_load", "mm.paging.kernel_tables_smp"], net: "none", extra: &["-smp", "8"], config: &[] },
];

/// Whether a boot of the gate's table carries `ktest_run=<run>` (a class's `Run("gate/...")` names it).
pub fn gate_boot_named(run: &str) -> bool {
    let line = format!("ktest_run={run}");
    GATE_BOOTS.iter().any(|b| b.config.contains(&line.as_str()))
}

/// Which half of the gate a step belongs to: A needs no QEMU (`cargo xtask test-host`, the integrator's run right
/// after the merge), B boots QEMU (`cargo xtask test-qemu`, the desk's run on a quiet host). `cargo xtask test` is A
/// then B; every step is in one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    A,
    B,
}

/// A gate step: its name (the summary line, `stable.txt`'s `step:`), whether an interim run never leaves it out
/// (builds, static checks, the ledger, and the steps whose single tests are left out one by one instead), what it
/// proves, and its half of the gate.
pub struct StepInfo {
    pub name: &'static str,
    pub always: bool,
    pub proves: &'static str,
    pub part: Part,
}

const fn a(name: &'static str, always: bool, proves: &'static str) -> StepInfo {
    StepInfo { name, always, proves, part: Part::A }
}

const fn b(name: &'static str, always: bool, proves: &'static str) -> StepInfo {
    StepInfo { name, always, proves, part: Part::B }
}

/// Every step of `cargo xtask test` in its order, part A first (`fullrun` runs them first, then `deps` and its
/// scripts). The source checks lead: a red of theirs shows in seconds, before any build. The seven
/// `cargo test` steps and the measure build run side by side; their lines come in this order when all have ended.
/// "sysroot" is B's: an A script that boots V2 builds it earlier (suite/gate.rs `Gate::script`).
pub const GATE_STEPS: &[StepInfo] = &[
    a("forbid-unsafe", true, "only the trusted crates use unsafe"),
    a("drop-bounds", true, "no Drop bound the drop check refuses"),
    a("home paths", true, "no tracked file names the home of whoever runs the gate"),
    a("build rules", true, "new code keeps the build rules a tool can see: no file grows past 800 lines, no swallowed result, no ignored or skipped test, a SAFETY line at every unsafe"),
    a("host tests", true, "every host test of the root workspace but the kernel passes"),
    a("user host tests", true, "the host tests of the user crates the gate names pass"),
    a("atspid tests", false, "atspid's own workspace's tests pass"),
    a("portald tests", false, "portald's own workspace's tests pass"),
    a("ctxd tests", false, "ctxd's own workspace's tests pass"),
    a("reaper (musl)", true, "the reaper's static musl binary passes its tests"),
    a("bitscomp tests", true, "bitscomp's host tests pass against the host's Mesa tree"),
    a("measure build", true, "the measuring kernel builds"),
    a("gm drmtrace tools", false, "the DRM trace tools work on the host's render node"),
    a("steam launcher", false, "the Steam launcher on a fake tree"),
    a("a11y launchers", false, "the accessibility bus in the Brave, LibreOffice and Steam launchers"),
    a("portal launchers", false, "the session bus and the portal in the Brave, LibreOffice and Steam launchers"),
    a("gm vkquake", false, "the vkQuake launcher on made-up trees"),
    a("minipc scripts", false, "the Mini-PC scripts against a stand-in for the machine"),
    a("test register", true, "every test has a fixed run and a proves line (or a row in the shrinking baseline)"),
    a("warnings", true, "not one compiler warning in any build the gate made"),
    b("sysroot", true, "the musl sysroot builds"),
    b("ledger start", true, "a fresh ledger for this gate"),
    b("ktest", false, "the plain ktest boot is green"),
    b("ktest nmi-nested", false, "the nested-NMI boot is green"),
    b("ktest config-secret", false, "the boot with made-up secrets is green"),
    b("ktest nmi-storm", false, "the NMI storm boot at 16 vCPUs is green"),
    b("ktest paging smp8", false, "the paging boots at 8 vCPUs are green"),
    b("ktest release", false, "the release kernel's Safe and Display tests are green within 48 KiB of stack"),
    b("scenario boots", true, "the scenario scripts the classes name, and the ones every gate runs, are green"),
    b("ledger", true, "every ktest ran in some run"),
];

/// `fullrun`'s own steps beside the gate's.
pub const FULLRUN_STEPS: &[StepInfo] = &[b("deps", false, "the dependency check of `cargo xtask deps` is green")];

/// A gate step that runs no test: a check of the sources or a build. The gate and `cargo xtask precheck` run the
/// same ones through this table, so the two cannot drift apart.
pub struct Check {
    pub name: &'static str,
    pub run: fn(&Path) -> Result<(), String>,
}

/// The source checks (0 to 1 s each), first in the gate and in precheck.
pub const SOURCE_CHECKS: &[Check] = &[
    Check { name: "forbid-unsafe", run: super::forbid_unsafe_gate },
    Check { name: "drop-bounds", run: crate::dropcheck::drop_bounds_gate },
    Check { name: "home paths", run: super::home_path_gate },
    Check { name: "build rules", run: crate::buildlint::build_rules_gate },
];

/// FD-1's measuring kernel; a target folder of its own, so it builds beside the host tests' builds.
pub const MEASURE_BUILD: Check = Check { name: "measure build", run: super::measure_build };

/// Every build the gate makes again, its compiler warnings counted (the ktest kernel, bitsboot and the user programs
/// of part B included, so part A counts their warnings too).
pub const WARNINGS: Check = Check { name: "warnings", run: super::warnings_gate };

/// The test register's lints: every test has a proves line and a fixed run, and the baseline and KNOWN-REDS name no
/// test that is gone. It lists the host test binaries and runs no test, so precheck has it too (build rule 12: a lane
/// sees a missing proves line itself, not first the integrator's part A).
pub const REGISTER: Check = Check { name: "test register", run: crate::testreg::lint_step };

/// What `cargo xtask precheck` runs, in its order: the source checks, the measure build, the register, the warnings.
/// No test.
pub fn precheck_checks() -> impl Iterator<Item = &'static Check> {
    SOURCE_CHECKS.iter().chain([&MEASURE_BUILD, &REGISTER, &WARNINGS])
}

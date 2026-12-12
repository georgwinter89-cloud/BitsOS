//! xtask: the host tool of the desk. `cargo xtask <cmd>` (alias in .cargo/config.toml).
mod abi_diff;
mod affected;
mod animset_stills;
mod buildlint;
mod cpio;
mod deps;
mod dropcheck;
mod firmware;
mod history;
mod history_cache;
mod image;
mod image_atspid;
mod interim;
mod pkgfile;
mod ktest;
mod ledger;
mod qemu;
mod qemu_sync;
mod reds;
mod refuse;
mod release;
mod sched;
mod sched_hist;
mod serve;
mod stable;
mod stick;
mod suite;
mod sysroot_need;
mod test_pairing;
mod testreg;
mod update_parts;
mod update_release;
mod util;

/// Expected `rustc -V` date of the pinned nightly. The desk bumps this (and rust-toolchain.toml's note) once a month.
pub const EXPECTED_RUSTC_DATE: &str = "2026-10-13";

const USAGE: &str = "usage: cargo xtask <command>
  build [--release] [--ktest]
  initrd [--out F] [--lock]
  image [--name N] [--gen G] [--config-extra \"k=v;k2=v2\"] [--firmware gaming-pc] [--release] [--ktest]
        [--test-pairing]   QEMU test images only: bitsmcp paired with the build tree's test key and full access for
                           it on /data (mcp=service; host/xtask/src/test_pairing.rs); every release path refuses it
  qemu [--name N] [--smp N] [--mem M] [--net none|user|igb|virtio] [--hostfwd H:G]... [--res WxH]
       [--display none|gtk] [--timeout S] [--quiet S] [--serial-log F] [--boot-retries N] [--boot stick|nvme] [-- extra qemu args]
  ktest [FILTER | --split f1,f2,... | --areas] [--timeout S] [--config-extra \"k=v;k2=v2\"] [--release] [--exclude-stable]
  test [--interim] [--base REV]   the whole gate, part A then part B (--interim: without host/tests/stable.txt's tests; never the
       integrator's full run)
  test-host [--base REV]   part A of the gate, everything without QEMU: source checks, host tests, host scripts, register, measure
       build, warnings
  test-qemu [--interim]   part B of the gate: every ktest boot and the scenarios, side by side under the host's budget
  precheck [--base REV]   the gate's source checks, measure build, test register and warnings; runs no test (last line GREEN: or
       RED:); --base: what the build-rule lints call new (default: the merge base of HEAD and main)
  stable-list [--min-green N] [--logs DIR]... [--cache F] [--out F] [--dry-run]
  tests list | lint | baseline | slow | boots | alone   (slow, boots, alone: [--results DIR]...)
  reds <gate run> --wave N [--results DIR]... [--base REV]   (the reds of a gate: rows, rule C1 reruns, lane search)
  reds --overdue --json --wave N   (the rows of plan/KNOWN-REDS.md the next wave owes, one JSON line each)
  fullrun [--quick] [--script-timeout S]
  stick --target <mountpoint> [--write] [--retire-v1 | --bundle D | --build | --confirm N | --prune ...] (cargo xtask stick --help)
  release-assets --version V [--out D] [--trees a,b|none] [--no-installer] (cargo xtask release-assets --help)
  update-release --version N --notes FILE [--publish] ... (cargo xtask update-release --help)
  serve --dir D --port P
  abi-diff [FILTER] [--host-only | --remote HOST:PORT --token T] [--port P] [--timeout S] [--smp N]
  deps
  animset-stills   (each shipped animation set's still start picture boot.png, drawn when its inputs changed; every
       image build does it first)
  lane-range <lane>   (the lane's ports, lo-hi)
  affected <base>     (the tests a change since <base> can affect; adds to a lane's own picks)
  pkgfile --name N --version V --bin PATH... [--desktop PATH] [--icon PNG] [--file SRC=DEST...] --out DIR   (a
       program as a pacman package file Georg opens and BitsOS installs, data files under usr/share/N/; reproducible)
  toolchain";

fn main() {
    util::forget_cargo_run_vars();
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() || argv[0] == "-h" || argv[0] == "--help" || argv[0] == "help" {
        println!("{USAGE}");
        return;
    }
    let cmd = argv.remove(0);
    let root = util::root();
    let a = util::Args::new(argv);
    let r = match cmd.as_str() {
        "build" => image::cmd_build(&root, a),
        "initrd" => image::cmd_initrd(&root, a),
        // A scenario's child: its seconds count as the scenario's image time.
        "image" => testreg::record::timed(testreg::record::Phase::Image, "xtask image", || image::cmd_image(&root, a)),
        "qemu" => qemu::cmd_qemu(&root, a),
        "ktest" => ktest::cmd_ktest(&root, a),
        "test" => suite::cmd_test(&root, a),
        "test-host" => suite::cmd_test_host(&root, a),
        "test-qemu" => suite::cmd_test_qemu(&root, a),
        "precheck" => suite::cmd_precheck(&root, a),
        "stable-list" => history::cmd_stable_list(&root, a),
        "tests" => testreg::cmd_tests(&root, a),
        "reds" => reds::cmd_reds(&root, a),
        "fullrun" => suite::cmd_fullrun(&root, a),
        "scenario" => suite::cmd_scenario(&root, a),
        "stick" => stick::cmd_stick(&root, a),
        "serve" => serve::cmd_serve(&root, a),
        "release-assets" => release::cmd_release_assets(&root, a),
        "update-release" => update_release::cmd_update_release(&root, a),
        "deps" => deps::cmd_deps(&root, a),
        "toolchain" => suite::cmd_toolchain(&root, a),
        "abi-diff" => abi_diff::cmd_abi_diff(&root, a),
        "lane-range" => util::cmd_lane_range(a),
        "animset-stills" => animset_stills::cmd_animset_stills(&root, a),
        "affected" => affected::cmd_affected(&root, a),
        "pkgfile" => pkgfile::cmd_pkgfile(&root, a),
        other => Err(format!("unknown command '{other}'\n{USAGE}")),
    };
    if let Err(e) = r {
        eprintln!("xtask: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
#[path = "desk_scripts_tests.rs"]
mod desk_scripts_tests;

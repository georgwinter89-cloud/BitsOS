//! Who owns a test: one table from a test's area (a ktest's first name word, a scenario's folder, a host test's crate)
//! to a lane code of `util::LANE_PORTS` (the lanes' own codes are their own rows). The rows that are no lane code
//! come from V2-LANES.md section 2 (who owns the crate the tests live in); an area in no row has no owner, said with
//! its reason, never a default one.
use crate::util::lane_range;

/// Folder name -> lane code: MC's scenarios live in host/tests/mcp/, SC's freeze suite in host/tests/freeze/
/// (V2-LANES §2). The runs give a script its lane's environment (ports, names) through this.
pub fn folder_lane(folder: &str) -> &str {
    match folder {
        "mcp" => "mc",
        "freeze" => "sc",
        // Wave 60's file view engine (lane FE runs on the us port range).
        "fv" => "us",
        // Wave 63's winetest comparison (lane WT runs on the us port range).
        "wt" => "us",
        l => l,
    }
}

/// Areas whose owner is not the area's own name (ktest prefixes, folders and crates alike).
const ROWS: &[(&str, &str)] = &[
    // ktest name words that are no lane code: the crate they live in (V2-LANES §2).
    ("sched", "sc"), ("block", "fs"), ("access", "fs"), ("snap", "vs"), ("mcp", "mc"),
    ("console", "in"), ("ab7", "ab"), ("db", "ul"),
    // The desk's own: the G0 contracts, the registry, the kernel crate, its smoke tests, the Gaming-PC's platform
    // round (GP-1's tests in several crates, the desk's machine work).
    ("contract", "desk"), ("kreg", "desk"), ("kernel", "desk"), ("smoke", "desk"), ("gp", "desk"),
    // Scenario folders of the desk's machine runs.
    ("minipc", "desk"), ("gamingpc", "desk"),
    // Host crates, by V2-LANES §2's rows.
    ("acpi", "cp"), ("platform", "cp"), ("time", "cp"), ("amdgpu-fmt", "gr"), ("amdgpu", "gx"), ("rdna4-core", "gx"),
    ("dcn314-regs", "gx"), ("dcn314-gen", "gx"), ("dcn401-regs", "gx"), ("dcn401-gen", "gx"), ("rdna4-regs", "gx"),
    ("rdna4-gen", "gx"), ("hdacodec", "sn"), ("hda", "sn"), ("snd", "sn"), ("usb-audio", "sn"), ("hidparse", "in"),
    ("usb-hid", "in"), ("console-cmds", "in"), ("rtw89-core", "wl"), ("rtw89", "wl"), ("wifi", "wl"), ("drm", "dr"),
    ("drm-gen", "dr"), ("bitsvol", "vs"), ("snapshots", "vs"), ("bitssnap", "vs"), ("fs-ext4", "fs"), ("fs-fat", "fs"),
    ("vfs", "fs"), ("vfs-sys", "fs"), ("bootinfo", "desk"), ("devmodel", "desk"), ("hal", "desk"), ("ktest", "desk"),
    ("uapi", "desk"), ("xtask", "desk"), ("crypt", "ks"), ("tpm", "ks"), ("display", "dp"), ("gopfb", "dp"),
    ("fch-wdt", "rb"), ("kexec", "rb"), ("klog", "rb"), ("klogd", "rb"), ("bitsjournal", "rb"), ("igc", "nw"),
    ("virtio-net", "nw"), ("net", "nw"), ("usb-core", "us"), ("usb-msd", "us"), ("xhci", "us"), ("ksync", "sc"),
    ("sched-mcp", "sc"), ("mm-core", "mm"), ("pci", "pc"), ("policy", "pm"), ("policy-mcp", "pm"), ("proc", "ab"),
    ("syscall", "ab"), ("abi-tests", "ab"), ("seccomp", "sx"), ("userland", "ul"), ("init", "ul"), ("bitsboot", "bt"),
    ("mcpreg", "mc"), ("mcp-wire", "mc"), ("fieldfilter", "rb"), ("seccompbpf", "mc"), ("gatelink", "mc"), ("bitsmcp", "mc"), ("bitsinstall", "mc"),
    ("bitsact", "ac"), ("brave-act", "ac"), ("svcevents", "cl"), ("settingsd", "cl"), ("bitspkg", "pk"),
    ("bitsrun", "pk"), ("bitsdisk", "nv"), ("nvme", "nv"), ("reaper", "gm"), ("ctxd", "cx"), ("bitscomp", "wy"), ("progwin", "wy"), ("progwin-demo", "wy"),
    // user/tools/ is UL's where no row names the tool.
    ("usys", "ul"), ("stress", "ul"), ("fetch", "ul"), ("procs", "ul"), ("bitsprof", "ul"), ("evtest", "ul"),
    ("fbtest", "ul"), ("memstress", "ul"), ("blkbench", "ul"), ("gpu-messung", "ul"), ("bits", "ul"),
    // Wave 60: the file view's engine and the shared .desktop reader (lane FE on the us port range).
    ("bitsfiles", "us"), ("desktopentry", "us"), ("papierkorb", "us"),
    // W63: the sticks' eject service (FS's sticks below /media, crates/fs-fat media.rs).
    ("bitseject", "fs"),
    // W64: the permissions service (PM-3); sudo with its hash library (lane STB, port range sp).
    ("permd", "pm"), ("sudo", "sp"), ("yescrypt", "sp"),
    // W66 AS-4: the PNG writer and reader (MCP's screen, the boot screen's still pictures).
    ("bitspng", "in"),
    // W68 UL-H: the shared HTTP client and server; W70 FZ: the FRITZ!Box service.
    ("httpc", "ul"), ("httpd", "ul"), ("fritzd", "ul"),
];

/// The lane that owns `area`, or why none does.
pub fn owner(area: &str) -> Result<String, String> {
    if let Some((_, lane)) = ROWS.iter().find(|(a, _)| *a == area) {
        return Ok(lane.to_string());
    }
    let code = folder_lane(area);
    match lane_range(code) {
        Some(_) => Ok(code.to_string()),
        None => Err(format!("{area} is in no row of the owner table (host/xtask/src/testreg/owner.rs) and no lane code")),
    }
}

/// A ktest's area: its name up to the first dot.
pub fn ktest_area(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every owner row names a lane code of util.rs, and no area twice.
    #[test]
    fn every_row_names_a_lane_and_no_area_twice() {
        let mut seen = std::collections::BTreeSet::new();
        for (area, lane) in ROWS {
            assert!(lane_range(lane).is_some(), "{area} -> {lane}: no lane code of util.rs");
            assert!(seen.insert(*area), "{area} twice");
        }
        for (area, lane) in [("mm", "mm"), ("mcp", "mc"), ("freeze", "sc"), ("sched", "sc"), ("bitsvol", "vs")] {
            assert_eq!(owner(area).as_deref(), Ok(lane));
        }
        assert!(owner("nobody-knows").unwrap_err().contains("no row"));
        assert_eq!(ktest_area("gx.vm.stall"), "gx");
    }
}

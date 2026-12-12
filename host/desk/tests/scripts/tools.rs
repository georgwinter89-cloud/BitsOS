use crate::common::*;

/// worktree.sh adds the worktree on its branch, writes the lane and copies the prebuilt trees but not pkg/cargo; it
/// refuses an existing folder, and a missing prebuilt tree before any worktree is made.
#[test]
fn worktree_sh_makes_a_ready_worktree() {
    let t = Tmp::new("wt");
    t.repo("checkout", &[("a.txt", "a\n")]);
    let trees = ["user/sysroot/out", "user/ports/bubblewrap/build", "user/ports/bubblewrap/out", "user/ports/busybox/build", "user/ports/busybox/out", "user/ports/llama-cpp/build", "user/ports/llama-cpp/out", "user/ports/wine-wayland/out", "target/xtask/pkg/stick", "target/xtask/pkg/bin", "target/xtask/pkg/locale", "target/xtask/pkg/cargo"];
    for d in trees {
        std::fs::create_dir_all(t.p("prebuilt").join(d)).unwrap();
        std::fs::write(t.p("prebuilt").join(d).join("f"), d).unwrap();
    }
    let (code, out) = run(t.bash(&[&script("worktree.sh"), &t.s("w"), "us", "main", "lane/US-x"]));
    assert_eq!(code, 0, "{out}");
    assert_eq!(t.read("w/.lane"), "us\n");
    assert_eq!(t.git("w", &["branch", "--show-current"]), "lane/US-x");
    for d in &trees[..11] {
        assert_eq!(t.read(&format!("w/{d}/f")), *d);
    }
    assert!(!t.p("w/target/xtask/pkg/cargo").exists(), "pkg/cargo was copied");
    let (code, out) = run(t.bash(&[&script("worktree.sh"), &t.s("w"), "us", "main"]));
    assert!(code == 2 && out.contains("exists already"), "{code}: {out}");
    std::fs::remove_dir_all(t.p("prebuilt/user/ports/busybox/out")).unwrap();
    let (code, out) = run(t.bash(&[&script("worktree.sh"), &t.s("w2"), "us", "main"]));
    assert!(code == 2 && out.contains("busybox/out is missing") && !t.p("w2").exists(), "{code}: {out}");
}

/// build.sh builds the release image the per-wave copies built (lean, fat LTO, one codegen unit, nice 19, no
/// BITSOS_ROOT, and no update test key: the image carries the release key) with the kernel flags left to .cargo/config.toml, then strips that image's kernel.
#[test]
fn build_sh_builds_the_release_image() {
    let t = Tmp::new("build");
    std::fs::create_dir_all(t.p("checkout/user/sysroot/out/sysroot")).unwrap();
    t.repo("w", &[("a.txt", "a\n")]);
    t.fake(
        "cargo",
        "echo \"cargo $* nice=$(sed 's/.*) //' /proc/$$/stat | cut -d' ' -f17) lean=$V2_LEAN lto=$CARGO_PROFILE_RELEASE_LTO cgu=$CARGO_PROFILE_RELEASE_CODEGEN_UNITS root=${BITSOS_ROOT-unset} key=${BITSOS_UPDATE_PUBKEY_FILE-unset} flags=${CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS-unset} sysroot=$V2_SYSROOT\" >>\"$CALLS\"\nmkdir -p target/xtask/esp-w99gp/BITSOS2/SYS/1 && echo k >target/xtask/esp-w99gp/BITSOS2/SYS/1/KERNEL",
    );
    t.fake("objcopy", "echo \"objcopy $*\" >>\"$CALLS\"");
    let mut c = t.bash(&[&script("build.sh"), &t.s("w"), "w99gp"]);
    c.env("CALLS", t.p("calls")).env("BITSOS_ROOT", "/x").env("BITSOS_UPDATE_PUBKEY_FILE", "/test/key.pub");
    let (code, out) = run(c);
    assert_eq!(code, 0, "{out}");
    let nice = (own_nice() + 19).min(19);
    let want = format!(
        "cargo xtask image --name w99gp --release nice={nice} lean=1 lto=fat cgu=1 root=unset key=unset flags=unset sysroot={}/user/sysroot/out/sysroot\nobjcopy --strip-debug {}/target/xtask/esp-w99gp/BITSOS2/SYS/1/KERNEL\n",
        t.s("checkout"),
        t.s("w")
    );
    assert_eq!(t.read("calls"), want);
}

/// install.sh and mcp.sh take the machine's address, the desk's address and the token from the machine file
/// outside git, refuse plainly without it, and hand node the push, the install with reboot, and the MCP call.
#[test]
fn install_and_mcp_take_the_machine_from_the_machine_file() {
    let t = Tmp::new("inst");
    t.repo("w", &[("a.txt", "a\n")]);
    std::fs::create_dir_all(t.p("w/target/xtask/esp-w99gp/BITSOS2/SYS/1")).unwrap();
    std::fs::create_dir_all(t.p("w/target/xtask/esp-w99gp/BITSOS2/bin")).unwrap();
    std::fs::write(t.p("w/target/xtask/esp-w99gp/BITSOS2/bin/bitscomp-gpu"), "b").unwrap();
    std::fs::write(t.p("token.txt"), "t").unwrap();
    t.fake("node", "echo \"node $*\" >>\"$CALLS\"");
    let inst = || {
        let mut c = t.bash(&[&script("install.sh"), "minipc", &t.s("w"), "w99gp"]);
        c.env("CALLS", t.p("calls"));
        run(c)
    };
    let (code, out) = inst();
    assert!(code == 2 && out.contains(&format!("{} is missing", t.s("desk.env"))), "{code}: {out}");
    std::fs::write(t.p("desk.env"), format!("MINIPC_HOST=192.168.100.20\nMCP_TOKEN_FILE={}\nMCP_TLS_DIR=/tls\n", t.s("token.txt"))).unwrap();
    let (code, out) = inst();
    assert!(code == 2 && out.contains("has no DESK_BIND= line"), "{code}: {out}");
    assert!(!t.p("calls").exists(), "node ran after a refusal");
    std::fs::write(t.p("desk.env"), format!("# test\nMINIPC_HOST=192.168.100.20\nDESK_BIND=192.168.100.10\nMCP_TOKEN_FILE={}\nMCP_TLS_DIR=/tls\n", t.s("token.txt"))).unwrap();
    let (code, out) = inst();
    assert_eq!(code, 0, "{out}");
    let esp = t.s("w/target/xtask/esp-w99gp/BITSOS2");
    let mcp = desk().join("../mcp").display().to_string();
    let tok = t.s("token.txt");
    let want = format!(
        "node {mcp}/push.mjs 192.168.100.20 --file {esp}/bin/bitscomp-gpu --to /boot/BITSOS2/bin/bitscomp-gpu --bind 192.168.100.10 --port 8774 --tls auto --token-file {tok}\n\
         node {mcp}/install.mjs 192.168.100.20 --bundle {esp}/SYS/1 --bind 192.168.100.10 --port 8773 --tls auto --reboot --token-file {tok}\n"
    );
    assert_eq!(t.read("calls"), want);
    let mut c = t.bash(&[&script("mcp.sh"), "minipc", "version"]);
    c.env("CALLS", t.p("calls2"));
    let (code, out) = run(c);
    assert_eq!(code, 0, "{out}");
    assert_eq!(t.read("calls2"), format!("node {mcp}/mcp-call.mjs 192.168.100.20 version {{}} --token-file {tok} --tls /tls\n"));
    let (code, out) = run(t.bash(&[&script("mcp.sh"), "gamingpc", "version"]));
    assert!(code == 2 && out.contains("has no GAMINGPC_HOST= line"), "{code}: {out}");
}

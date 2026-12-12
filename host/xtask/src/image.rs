//! build, initrd and image: kernel + loader + user programs -> cpio -> ESP tree -> FAT32 image.
use crate::cpio;
use crate::util::*;
#[path = "package.rs"]
pub mod package;
#[path = "image_cache.rs"]
pub mod cache;
#[path = "image_stamp.rs"]
pub mod stamp;
use std::path::{Path, PathBuf};
use std::process::Command;

const DEFAULT_CONFIG: &str = include_str!("../default-config.txt");
/// Fixed identity of the test stick (32 hex digits, no newline).
pub const TEST_STICK_ID: &str = "00112233445566778899aabbccddeeff";

#[derive(Clone, Copy, Default)]
pub struct BuildOpts {
    pub release: bool,
    pub ktest: bool,
}

impl BuildOpts {
    pub fn parse(a: &mut Args) -> BuildOpts {
        BuildOpts { release: a.flag("--release"), ktest: a.flag("--ktest") }
    }
    pub fn profile(&self) -> &'static str {
        if self.release { "release" } else { "debug" }
    }
}

pub struct Artefacts {
    pub kernel: PathBuf,
    pub bitsboot: PathBuf,
    /// (name under /bin, file); a library of the set (a name with `.so`) goes to its Linux path instead
    /// (`package::lib_dest`: /usr/lib, the loader too; /lib64 links there).
    pub programs: Vec<(String, PathBuf)>,
    /// UL-5: files for the stick, from `user/packaging/manifest.txt`: programs in `BITSOS2/bin`, YT-2's trees in
    /// `BITSOS2/<dir>` (V2: `/boot/...`). The initramfs's package.txt lists exactly these.
    pub stick: Vec<package::StickFile>,
}

pub fn build(root: &Path, o: BuildOpts) -> Result<Artefacts, String> {
    build_with(root, o, lean_env())
}

/// V2_LEAN=1 (desk 24.10., Georg's "richtige Endfassung"): the everyday stick image without test programs.
fn lean_env() -> bool {
    std::env::var_os("V2_LEAN").is_some()
}

/// `build` with the lean choice made by the caller (`release-assets` always builds the lean image).
pub fn build_with(root: &Path, o: BuildOpts, lean: bool) -> Result<Artefacts, String> {
    let kernel = build_kernel(root, o)?;
    println!("kernel:   {}", kernel.display());

    let mut b = cargo(root);
    b.args(["build", "-p", "bitsboot", "--target", "x86_64-unknown-uefi"]);
    if o.release {
        b.arg("--release");
    }
    run_status(&mut b, "building bitsboot")?;
    let bitsboot = root.join("target/x86_64-unknown-uefi").join(o.profile()).join("bitsboot.efi");
    println!("bitsboot: {}", bitsboot.display());

    let (programs, stick) = build_packaged(root, lean)?;
    for (n, p) in &programs {
        let at = package::lib_dest(n).unwrap_or_else(|| format!("bin/{n}"));
        println!("user:     /{at} <- {}", p.display());
    }
    if programs.is_empty() {
        println!("user:     (no user programs)");
    }
    for l in package::stick_summary(&stick) {
        println!("stick:    {l}");
    }
    Ok(Artefacts { kernel, bitsboot, programs, stick })
}

/// The user programs plus the package (UL-5): the manifest's programs and the glibc library set, sorted.
fn build_packaged(root: &Path, lean: bool) -> Result<(Vec<(String, PathBuf)>, Vec<package::StickFile>), String> {
    let mut programs = build_user(root, lean)?;
    let pkg = package::build(root, &programs)?;
    programs.extend(pkg.initrd);
    programs.sort();
    Ok((programs, pkg.stick))
}

/// Builds the kernel and copies it to a path of its own per profile and feature set
/// (`target/xtask/kernel-<profile>-<ktest|plain>`). Cargo writes both feature sets to the same file, so parallel
/// scenario chains (`fullrun`) building `--ktest` and plain images raced and booted the wrong kernel (US-2 change
/// request): the build and the copy run under one file lock, and the copy lands by rename (readers see a whole
/// file).
fn build_kernel(root: &Path, o: BuildOpts) -> Result<PathBuf, String> {
    let x = xdir(root);
    std::fs::create_dir_all(&x).map_err(|e| format!("{}: {e}", x.display()))?;
    let lock_path = x.join("kernel-build.lock");
    let lock = lock_file(&lock_path)?;
    let mut k = cargo(root);
    k.args(["build", "-p", "kernel", "--target", "x86_64-unknown-none"]);
    if o.release {
        k.arg("--release");
    }
    if o.ktest {
        k.args(["--features", "ktest"]);
    }
    run_status(&mut k, "building kernel")?;
    let built = root.join("target/x86_64-unknown-none").join(o.profile()).join("kernel");
    let out = x.join(format!("kernel-{}-{}", o.profile(), if o.ktest { "ktest" } else { "plain" }));
    // A debug kernel is 535 MB: comparing costs a read, copying a write of it per image (2 to 4 s).
    if out.exists() && package::same_bytes(&built, &out)? {
        return Ok(out);
    }
    let tmp = x.join(format!("kernel-{}-{}.tmp{}", o.profile(), if o.ktest { "ktest" } else { "plain" }, std::process::id()));
    std::fs::copy(&built, &tmp).map_err(|e| format!("copy {} -> {}: {e}", built.display(), tmp.display()))?;
    std::fs::rename(&tmp, &out).map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), out.display()))?;
    drop(lock);
    Ok(out)
}

/// A program cargo just built that cannot be read is an error: it would be missing from the image without a word.
fn is_elf(p: &Path) -> Result<bool, String> {
    std::fs::read(p).map(|b| b.starts_with(b"\x7fELF")).map_err(|e| format!("{}: {e}", p.display()))
}

/// Test-only programs a V2_LEAN image leaves out (the ABI-diff set is skipped as a whole).
const LEAN_DROP: &[&str] = &["hello", "hello-rs", "abi-a", "abi-b", "abi-c", "evtest", "fbtest", "mcp-fakesvc", "memstress", "stress", "atspid-fake", "portald-fake", "portald-client"];

/// The `executable` paths of cargo's `compiler-artifact` messages (`--message-format=json`); cargo writes paths
/// as JSON strings, so a backslash or quote in a path is escaped and such a path is skipped (none in the tree).
fn built_executables(json_lines: &str) -> Vec<PathBuf> {
    const KEY: &str = "\"executable\":\"";
    json_lines
        .lines()
        .filter(|l| l.contains("\"reason\":\"compiler-artifact\""))
        .filter_map(|l| {
            let rest = &l[l.find(KEY)? + KEY.len()..];
            let path = &rest[..rest.find('"')?];
            (!path.contains('\\')).then(|| PathBuf::from(path))
        })
        .collect()
}

/// PK-6b CR: the clock floor for bitspkg's key validity (pgp/trust.rs `clock_floor`): the time of the commit the
/// generation is built from, in Unix seconds. A commit time, not the build time, so a rebuild of the same commit
/// gives the same programs; it is never later than the build. Empty when git cannot say (bitspkg then keeps its
/// hand floor: no git, or not a git checkout; git that cannot start for another reason is reported).
pub fn build_epoch(root: &Path) -> String {
    let git = Command::new("git").current_dir(root).args(["log", "-1", "--format=%ct"]).output();
    report_absent(git, || "build epoch: cannot start git".into())
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or_default()
}

fn build_user(root: &Path, lean: bool) -> Result<Vec<(String, PathBuf)>, String> {
    let user = root.join("user");
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    if user.join("Cargo.toml").is_file() {
        let tdir = root.join("target/user");
        // The user workspace has its own toolchain file (stable); run from its directory so it applies.
        let mut c = Command::new("cargo");
        c.current_dir(&user)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("RUSTUP_TOOLCHAIN")
            .env("BITSOS_BUILD_EPOCH", build_epoch(root))
            .args(["build", "--manifest-path", "Cargo.toml", "--target", "x86_64-unknown-linux-musl", "--release"])
            .args(["--message-format=json-render-diagnostics", "--target-dir"])
            .arg(&tdir)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit());
        eprintln!("xtask: building user programs");
        let o = c.output().map_err(|e| format!("building user programs: cannot start: {e}"))?;
        if !o.status.success() {
            return Err(format!("building user programs: failed ({})", o.status));
        }
        // Only the programs this build produced (C1): the release folder keeps the binaries of crates that were
        // deleted since (alsa-test), and a folder listing put them into every image.
        for p in built_executables(&String::from_utf8_lossy(&o.stdout)) {
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if p.is_file() && !name.is_empty() && is_elf(&p)? && !out.iter().any(|(n, _)| *n == name) {
                out.push((name, p));
            }
        }
        out.sort();
    } else {
        eprintln!("xtask: no user/Cargo.toml yet, skipping Rust user programs");
    }
    out.extend(build_c(root)?);
    // AB-3 change request 3 (INT-A1): AB's ABI-diff programs (user/abi-tests/{c,rust}) in every image, so the
    // Mini-PC can `run abi-time` and `abi-diff --remote` diffs real hardware. They need UL-1's musl sysroot; only
    // when it is already built (`cargo xtask abi-diff` builds it once) or V2_SYSROOT names one, so a plain build
    // never starts the long sysroot build. A failure leaves them out with a warning.
    let sysroot_ready = std::env::var_os("V2_SYSROOT").is_some() || root.join("user/sysroot/out/sysroot/usr/lib/libc.a").is_file();
    if lean {
        out.retain(|(n, _)| !LEAN_DROP.contains(&n.as_str()));
    }
    if sysroot_ready && !lean {
        match crate::abi_diff::build_programs(root) {
            Ok(p) => {
                for (n, f) in p {
                    if !out.iter().any(|(m, _)| *m == n) {
                        out.push((n, f));
                    }
                }
            }
            Err(e) => eprintln!("xtask: warning: ABI-diff programs not in the image: {e}"),
        }
    } else {
        eprintln!("xtask: note: no musl sysroot yet (user/sysroot/out): the ABI-diff programs are not in the image (cargo xtask abi-diff builds it once)");
    }
    if sysroot_ready {
        if let Some(bb) = build_busybox(root) {
            out.retain(|(n, _)| n != "busybox");
            out.push(("busybox".to_string(), bb));
        }
        // INT-W27b (SX-3b CR2): bubblewrap 0.13.1 as /bin/bwrap (138 KB, static-pie), for the Steam container and
        // Brave's launcher (a real bwrap on PATH wins over its stand-in); also in the lean image.
        if let Some(bw) = build_port(root, "bubblewrap", "bwrap") {
            out.retain(|(n, _)| n != "bwrap");
            out.push(("bwrap".to_string(), bw));
        }
    }
    bwrap_beside_bitsrun(&out, lean, package::optional())?;
    // DB5a: the accessibility bus and Durchblick's bridge; wave 62: the session bus and the file dialog's portal
    // (their test programs not in the lean image).
    out.retain(|(n, _)| !crate::image_atspid::programs().any(|p| p == n));
    out.extend(crate::image_atspid::build(root)?.into_iter().filter(|(n, _)| !lean || !LEAN_DROP.contains(&n.as_str())));
    // CX-5: the context service and its model runner (static musl both); the model file is data, never here.
    out.retain(|(n, _)| n != "ctxd" && n != "ctxd-llama");
    out.push(("ctxd".to_string(), build_ctxd(root)?));
    match sysroot_ready.then(|| build_port(root, "llama-cpp", "ctxd-llama")).flatten() {
        Some(l) => out.push(("ctxd-llama".to_string(), l)),
        None => {
            let what = "no /bin/ctxd-llama (user/ports/llama-cpp needs the musl sysroot and its tarball in the download cache): the context service searches by keywords only";
            if lean && !package::optional() {
                return Err(format!("{what}; V2_PKG_OPTIONAL=1 builds the image without it"));
            }
            eprintln!("xtask: note: {what}");
        }
    }
    out.sort();
    Ok(out)
}

/// CX-5: ctxd is a cargo workspace of its own (its crates.io set stays out of user/Cargo.lock): built static
/// musl like the user programs (`--locked --offline`, the stable toolchain of user/), then stripped into
/// target/xtask/ctxd (8.9 instead of 11.5 MB in the initramfs).
fn build_ctxd(root: &Path) -> Result<PathBuf, String> {
    let dir = root.join("user/services/ctxd");
    let tdir = root.join("target/ctxd");
    let mut c = Command::new("cargo");
    c.current_dir(&dir)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("RUSTUP_TOOLCHAIN")
        .args(["build", "--release", "--locked", "--offline", "--target", "x86_64-unknown-linux-musl", "--target-dir"])
        .arg(&tdir);
    run_status(&mut c, "building ctxd (user/services/ctxd)")?;
    let built = tdir.join("x86_64-unknown-linux-musl/release/ctxd");
    let out = xdir(root).join("ctxd");
    let tmp = xdir(root).join(format!("ctxd.tmp{}", std::process::id()));
    let st = Command::new("llvm-strip").arg("-o").arg(&tmp).arg(&built).status().map_err(|e| format!("llvm-strip: {e}"))?;
    if !st.success() {
        return Err(format!("llvm-strip {} failed ({st})", built.display()));
    }
    std::fs::rename(&tmp, &out).map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), out.display()))?;
    Ok(out)
}

/// PK-B D3: bitsrun starts every repository program through /bin/bwrap, and bwrap comes only with the musl
/// sysroot. A lean image goes to a real machine, so one without it is an error there (a note under
/// V2_PKG_OPTIONAL=1); a test image without it only says so.
fn bwrap_beside_bitsrun(programs: &[(String, PathBuf)], lean: bool, optional: bool) -> Result<(), String> {
    let has = |name: &str| programs.iter().any(|(n, _)| n == name);
    if !has("bitsrun") || has("bwrap") {
        return Ok(());
    }
    let what = "the image has /bin/bitsrun but no /bin/bwrap, so installed programs will not start: bwrap needs the musl sysroot (set V2_SYSROOT, or cargo xtask abi-diff builds it once)";
    if lean && !optional {
        return Err(format!("{what}; V2_PKG_OPTIONAL=1 builds the image without it"));
    }
    eprintln!("xtask: note: {what}");
    Ok(())
}

/// UL-3a: BusyBox from user/ports/busybox (build.sh is idempotent and never downloads here: V2_OFFLINE=1; its
/// README says how the one tarball gets into the download cache). Missing tarball or a failed build: not in the
/// image, with a note; the ul.bb.* ktests then skip.
fn build_busybox(root: &Path) -> Option<PathBuf> {
    build_port(root, "busybox", "busybox")
}

/// A program `out/<bin>` of user/ports/<port> made by its idempotent, offline build.sh (V2_OFFLINE=1), or None with
/// a note (missing tarball, failed build).
fn build_port(root: &Path, port: &str, bin: &str) -> Option<PathBuf> {
    let dir = root.join("user/ports").join(port);
    if !dir.join("build.sh").is_file() {
        return None;
    }
    let o = Command::new("sh").arg(dir.join("build.sh")).env("V2_OFFLINE", "1").output();
    match o {
        Ok(o) if o.status.success() && dir.join("out").join(bin).is_file() => Some(dir.join("out").join(bin)),
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            eprintln!("xtask: note: {bin} not in the image: {}", err.lines().last().unwrap_or("build.sh failed"));
            None
        }
        Err(e) => {
            eprintln!("xtask: note: {bin} not in the image: {e}");
            None
        }
    }
}

/// Every user/c/*.c (the smoke programs) and host/tests/fs/progs/*.c (FS's syscall case runner, ktest
/// fs.calls.linux_cases; FS-1 change request 3) as a static musl program using the self-contained musl pieces of
/// the Rust sysroot. A program that does not link is skipped with a warning; the full sysroot is item UL-1.
fn build_c(root: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut srcs: Vec<PathBuf> = Vec::new();
    for cdir in [root.join("user/c"), root.join("host/tests/fs/progs")] {
        // A folder that is not there has no programs; one that cannot be read would leave them out without a word.
        srcs.extend(list_dir_if_there(&cdir)?.unwrap_or_default().into_iter().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "c")));
    }
    srcs.sort();
    if srcs.is_empty() {
        return Ok(Vec::new());
    }
    let sysroot = Command::new("rustc").current_dir(root).args(["--print", "sysroot"]).output();
    let sysroot = match sysroot {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            eprintln!("xtask: warning: rustc --print sysroot failed ({}), skipping C programs", o.status);
            return Ok(Vec::new());
        }
        Err(e) => {
            eprintln!("xtask: warning: rustc --print sysroot failed ({e}), skipping C programs");
            return Ok(Vec::new());
        }
    };
    let sc = PathBuf::from(String::from_utf8_lossy(&sysroot.stdout).trim())
        .join("lib/rustlib/x86_64-unknown-linux-musl/lib/self-contained");
    let odir = crate::util::xdir(root).join("cbin");
    // Without it every program below fails to link and is skipped with its warning, as always.
    report(std::fs::create_dir_all(&odir), || format!("cannot create {}", odir.display()));
    let mut out = Vec::new();
    for s in srcs {
        let name = s.file_stem().unwrap().to_string_lossy().to_string();
        let exe = odir.join(&name);
        let mut c = Command::new("clang");
        c.args(["--target=x86_64-linux-gnu", "-static", "-nostdlib", "-O2", "-fno-stack-protector", "-fno-pie"])
            .arg(sc.join("crt1.o"))
            .arg(sc.join("crti.o"))
            .arg(&s)
            .arg(sc.join("libc.a"))
            .arg(sc.join("crtn.o"));
        match stamp::compile(&mut c, &exe, &format!("building {name} (C, self-contained musl)")) {
            Ok(_) => out.push((name, exe)),
            Err(e) => warn(&format!("C program {}", s.display()), &format!("did not build/link with the self-contained musl ({e}); skipped (full sysroot is UL-1)")),
        }
    }
    Ok(out)
}

/// AS-4: the animation sets' still start pictures, before their folder goes into the initramfs (and its key).
fn stills(root: &Path) -> Result<(), String> {
    for l in crate::animset_stills::ensure(root)? {
        println!("stills:   {l}");
    }
    Ok(())
}

/// Every entry of the initramfs but the kernel's symbols, in their order; `stick` is the image's stick files.
fn initrd_entries(root: &Path, programs: &[(String, PathBuf)], stick: &[package::StickFile]) -> Result<Vec<cpio::Entry>, String> {
    stills(root)?;
    let extra = package::initrd_extra(root, programs, stick, package::installed().as_deref())?;
    Ok(in_order(head_entries(root, programs)?, extra, tail_entries(root)?))
}

/// The order of the initramfs's parts (a release's bytes depend on it): the programs and their links, the
/// package's part, the rest.
fn in_order(mut head: Vec<cpio::Entry>, extra: Vec<cpio::Entry>, tail: Vec<cpio::Entry>) -> Vec<cpio::Entry> {
    head.extend(extra);
    head.extend(tail);
    head
}

/// STB: the set-uid root programs (the initramfs is root's; the stick's FAT keeps no set-uid bit, so they live here).
pub const SETUID: [&str; 2] = ["sudo", "passwd"];

/// A program's mode in the initramfs: 04755 for `SETUID`, else 0755.
fn program_perm(name: &str) -> u32 {
    if SETUID.contains(&name) { 0o4755 } else { 0o755 }
}

/// The programs and their links, which come before the package's part.
fn head_entries(root: &Path, programs: &[(String, PathBuf)]) -> Result<Vec<cpio::Entry>, String> {
    let mut v = Vec::new();
    for (n, p) in programs {
        let data = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        let dest = package::lib_dest(n).unwrap_or_else(|| format!("bin/{n}"));
        v.push(cpio::file(&dest, program_perm(n), data));
    }
    // BusyBox's applets as links next to it (out/applets beside the binary); a real program of the same name wins.
    if let Some((_, bb)) = programs.iter().find(|(n, _)| n == "busybox") {
        // build.sh writes the list beside the binary: without it the image would lack /bin/ls and the rest.
        let file = bb.with_file_name("applets");
        let list = std::fs::read_to_string(&file).map_err(|e| format!("busybox applets {}: {e}", file.display()))?;
        for a in list.lines().map(str::trim).filter(|a| !a.is_empty() && !a.contains('/')) {
            if !programs.iter().any(|(n, _)| n == a) {
                v.push(cpio::symlink(&format!("bin/{a}"), "busybox"));
            }
        }
    }
    // EINS-D: the scripting set's commands (python3, git, ...) start through bits (user/tools/bits/skripte.txt).
    if programs.iter().any(|(n, _)| n == "bits") {
        let file = root.join("user/tools/bits/skripte.txt");
        let set = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        for c in set.lines().map(|l| before(l, "#")).flat_map(|l| l.split_whitespace().skip(1).map(str::to_string).collect::<Vec<_>>()) {
            let link = format!("bin/{c}");
            if !programs.iter().any(|(n, _)| *n == c) && !v.iter().any(|e| e.name == link) {
                v.push(cpio::symlink(&link, "bits"));
            }
        }
    }
    Ok(v)
}

/// What comes after the package's part (UL-5: merged-/usr links, the UL-4a CA bundle, licence texts,
/// /usr/share/bitsos/package.txt; `package::initrd_extra`).
fn tail_entries(root: &Path) -> Result<Vec<cpio::Entry>, String> {
    let mut v = Vec::new();
    let extra = root.join("host/xtask/initrd-extra");
    if extra.is_dir() {
        add_dir(&extra, &extra, &mut v)?;
    }
    // GP-NET: firmware a driver needs before the stick is readable; nothing unless V2_FW_INITRD=1.
    v.extend(crate::firmware::initrd(root)?);
    // UPDATE: the build's version number beside the kernel's mark (both halves of a bundle name the same one). Read
    // at run time: the kernel's build sees the same variable (crates/bitsver/build.rs), xtask's own build may not.
    if let Some(n) = version_env()? {
        v.push(cpio::file(&String::from_utf8_lossy(bitsver::INITRD_ENTRY), 0o644, format!("{n}\n").into_bytes()));
    }
    Ok(v)
}

/// `BITSOS_VERSION` as crates/bitsver/build.rs takes it (unset or empty: a development build).
pub fn version_env() -> Result<Option<u32>, String> {
    let Some(v) = env_var("BITSOS_VERSION") else { return Ok(None) };
    let v = v.trim();
    if v.is_empty() {
        return Ok(None);
    }
    match v.parse::<u32>() {
        Ok(n) if v.bytes().all(|b| b.is_ascii_digit()) && (1..=99_999_999).contains(&n) => Ok(Some(n)),
        _ => Err(format!("BITSOS_VERSION={v:?}: a version is a whole number from 1 to 99999999")),
    }
}

fn add_dir(base: &Path, d: &Path, v: &mut Vec<cpio::Entry>) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut es = list_dir(d)?;
    es.sort_by_key(|e| e.file_name());
    for e in es {
        let p = e.path();
        let rel = p.strip_prefix(base).unwrap().to_string_lossy().to_string();
        if p.is_dir() {
            add_dir(base, &p, v)?;
        } else if p.is_file() {
            let perm = std::fs::metadata(&p).map_err(|e| e.to_string())?.permissions().mode() & 0o777;
            v.push(cpio::file(&rel, perm, std::fs::read(&p).map_err(|e| e.to_string())?));
        }
    }
    Ok(())
}

/// RB-2: the initramfs with `boot/kernel.syms`, the code symbols of exactly this kernel file (`nm -n -C
/// --defined-only`, lines of type t/T/w/W), so backtraces name functions after every boot and every Reload.
/// Without `nm` the initramfs is made without it (backtraces show addresses) and xtask says so. Wave 59: kept by
/// the content of its inputs (`cache`); the part around the package is cheap and keyed as it is, the package's
/// part by what it reads.
pub fn initrd_bytes_for(root: &Path, programs: &[(String, PathBuf)], stick: &[package::StickFile], kernel: &Path) -> Result<Vec<u8>, String> {
    stills(root)?;
    let head = head_entries(root, programs)?;
    let mut tail = tail_entries(root)?;
    tail.extend(kernel_syms(kernel));
    let installed = package::installed();
    let mut k = cache::Inputs::default();
    let exe = std::env::current_exe().map_err(|e| format!("the xtask binary: {e}"))?;
    k.content("xtask binary", &exe);
    k.entries("head", &head);
    k.entries("tail", &tail);
    package::key_inputs(root, programs, stick, installed.as_deref(), &mut k)?;
    cache::get_or_build(root, &k.key(), || {
        let extra = package::initrd_extra(root, programs, stick, installed.as_deref())?;
        Ok(cpio::write(&in_order(head, extra, tail)))
    })
}

fn kernel_syms(kernel: &Path) -> Option<cpio::Entry> {
    let warn_nm = |e: &dyn std::fmt::Display| warn(&format!("nm failed on {}", kernel.display()), &format!("{e}: no boot/kernel.syms (backtraces show addresses only)"));
    match Command::new("nm").args(["-n", "-C", "--defined-only"]).arg(kernel).output() {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            let mut syms = String::new();
            for l in text.lines() {
                let b = l.as_bytes();
                if b.len() > 19 && b[16] == b' ' && b[18] == b' ' && matches!(b[17], b't' | b'T' | b'w' | b'W') {
                    syms.push_str(l);
                    syms.push('\n');
                }
            }
            Some(cpio::file("boot/kernel.syms", 0o644, syms.into_bytes()))
        }
        Ok(o) => {
            warn_nm(&o.status);
            None
        }
        Err(e) => {
            warn_nm(&e);
            None
        }
    }
}

pub fn cmd_initrd(root: &Path, mut a: Args) -> Result<(), String> {
    let out = a.value("--out")?.map(PathBuf::from).unwrap_or_else(|| xdir(root).join("initrd.cpio"));
    let lock = a.flag("--lock");
    // Takes the build flags out of the arguments; the initramfs is the same for every kernel build.
    BuildOpts::parse(&mut a);
    a.positionals()?;
    let (programs, stick) = build_packaged(root, lean_env())?;
    std::fs::create_dir_all(out.parent().unwrap_or(Path::new("."))).map_err(|e| e.to_string())?;
    let entries = initrd_entries(root, &programs, &stick)?;
    let list = entries.iter().find(|e| e.name == package::LIST).map(|e| String::from_utf8_lossy(&e.data).into_owned()).expect("initrd_extra always adds the package list");
    let bytes = cpio::write(&entries);
    std::fs::write(&out, &bytes).map_err(|e| e.to_string())?;
    println!("initrd: {} ({} bytes, {} programs, {} for the stick)", out.display(), bytes.len(), programs.len(), stick.len());
    if lock {
        let n = package::write_lock(root, &list)?;
        println!("initrd: {} written ({n} libraries)", package::LOCK);
    }
    Ok(())
}

pub struct ImageOpts {
    pub name: String,
    pub generation: u32,
    pub config_extra: Vec<String>,
    pub build: BuildOpts,
    /// QEMU test images only: the prepared pairing and full-access grant (`test_pairing`).
    pub test_pairing: bool,
}

impl ImageOpts {
    pub fn parse(a: &mut Args) -> Result<ImageOpts, String> {
        let name = a.value("--name")?.unwrap_or_else(|| "test".into());
        let generation = a.num::<u32>("--gen")?.unwrap_or(1);
        if let Some(sets) = a.value("--firmware")? {
            crate::firmware::ask(&sets)?;
        }
        let extra = a.value("--config-extra")?.unwrap_or_default();
        let config_extra = extra.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
        let test_pairing = a.flag("--test-pairing");
        Ok(ImageOpts { name, generation, config_extra, build: BuildOpts::parse(a), test_pairing })
    }
}

pub fn safe_name(n: &str) -> Result<(), String> {
    if n.is_empty() || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("name '{n}': only letters, digits, - and _ are allowed"));
    }
    Ok(())
}

pub fn config_text(extra: &[String]) -> String {
    let mut s = DEFAULT_CONFIG.to_string();
    if !s.ends_with('\n') {
        s.push('\n');
    }
    for l in extra {
        s.push_str(l);
        s.push('\n');
    }
    s
}

/// Builds everything and returns the path of `target/xtask/<name>.img`.
pub fn make_image(root: &Path, o: &ImageOpts) -> Result<PathBuf, String> {
    safe_name(&o.name)?;
    let art = build(root, o.build)?;
    make_image_from(root, o, &art)
}

/// TS-1: a scenario's boots say which run they are (`ktest_run=`, the classes Run and RunHw), unless the script names
/// one itself. The runner sets BITSOS_KTEST_RUN to `<folder>/<script>`; a script may name a run it shares with another.
fn with_run(extra: &[String]) -> Vec<String> {
    let mut v = extra.to_vec();
    if let Some(run) = env_var("BITSOS_KTEST_RUN")
        && !run.is_empty()
        && !v.iter().any(|l| l.starts_with("ktest_run="))
    {
        v.push(format!("ktest_run={run}"));
    }
    v
}

/// TS-1: each tree on the stick carries its own list of files (`PKGLIST.TXT`), made from what was just copied: the
/// tree's tests compare the stick with this list, not with the image's, which is built from the host's files of that
/// day (Mini-PC 3.11.: libfribidi updated since the tree was copied).
fn tree_lists<'a>(esp: &Path, rels: impl Iterator<Item = &'a str>) -> Result<(), String> {
    for (tree, text) in tree_list_texts(rels.map(|r| (r, esp.join(r))))? {
        std::fs::write(esp.join(&tree).join("PKGLIST.TXT"), text).map_err(|e| format!("{tree}/PKGLIST.TXT: {e}"))?;
    }
    Ok(())
}

/// Each tree's `PKGLIST.TXT` (`BITSOS2/<tree>` -> text) for its files (path below the stick's root, file with
/// the bytes), in the order given: `release-assets` packs the same list `xtask image` writes.
pub fn tree_list_texts<'a>(files: impl Iterator<Item = (&'a str, PathBuf)>) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut trees: std::collections::BTreeMap<String, String> = Default::default();
    for (rel, file) in files {
        // BITSOS2/<tree>/<path>
        let mut parts = rel.match_indices('/').map(|(i, _)| i);
        if let Some(end) = parts.nth(1) {
            let data = std::fs::read(&file).map_err(|e| format!("{rel}: {e}"))?;
            let text = trees.entry(rel[..end].to_string()).or_default();
            text.push_str(&package::list_line("stick", &format!("/boot/{rel}"), &data));
            text.push('\n');
        }
    }
    Ok(trees)
}

pub fn make_image_from(root: &Path, o: &ImageOpts, art: &Artefacts) -> Result<PathBuf, String> {
    safe_name(&o.name)?;
    let x = xdir(root);
    let esp = x.join(format!("esp-{}", o.name));
    // mcopy copies the whole tree: an old file left in it would go into this image.
    clear_dir(&esp)?;
    let sys = esp.join(format!("BITSOS2/SYS/{}", o.generation));
    let boot = esp.join("EFI/BOOT");
    for d in [&sys, &boot] {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let cp = |from: &Path, to: PathBuf| std::fs::copy(from, &to).map(|_| ()).map_err(|e| format!("copy {} -> {}: {e}", from.display(), to.display()));
    cp(&art.bitsboot, boot.join("BOOTX64.EFI"))?;
    cp(&art.kernel, sys.join("KERNEL"))?;
    std::fs::write(sys.join("INITRD"), initrd_bytes_for(root, &art.programs, &art.stick, &art.kernel)?).map_err(|e| e.to_string())?;
    let (extra, prepared) = if o.test_pairing { crate::test_pairing::config(&o.config_extra).map(|(v, mb)| (v, Some(mb)))? } else { (o.config_extra.clone(), None) };
    std::fs::write(esp.join("BITSOS2/CONFIG.TXT"), config_text(&with_run(&extra))).map_err(|e| e.to_string())?;
    std::fs::write(esp.join("BITSOS2/STICK.ID"), TEST_STICK_ID).map_err(|e| e.to_string())?;
    // UL-5: the manifest's stick programs in \BITSOS2\bin (V2: /boot/BITSOS2/bin); YT-2's trees only when
    // `tree_wanted` says so (V2_STICK_TREES: Georg 30.10., programs are tested on the Mini-PC only).
    let env = env_var("V2_STICK_TREES");
    for package::StickFile { rel, file: p, .. } in art.stick.iter().filter(|s| !package::is_tree_file(&s.rel) || tree_wanted(&s.rel, env.as_deref())) {
        let to = esp.join(rel);
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        cp(p, to)?;
    }
    tree_lists(&esp, art.stick.iter().map(|s| s.rel.as_str()).filter(|rel| package::is_tree_file(rel) && tree_wanted(rel, env.as_deref())))?;
    // UPD-4: every stick file (trees too, whether this image carries them or not) for `update-release`.
    if let Some(list) = std::env::var_os("V2_STICK_LIST") {
        let text: String = art.stick.iter().map(|s| format!("{}\t{}\n", s.rel, s.file.display())).collect();
        std::fs::write(&list, text).map_err(|e| format!("V2_STICK_LIST {}: {e}", std::path::Path::new(&list).display()))?;
    }
    // GX-7a: the GPU firmware the amdgpu modules need, decompressed from the host's linux-firmware-amdgpu, with
    // its licence (crate::firmware; never in git).
    crate::firmware::copy(root, &esp)?;
    if let Some(mb) = prepared {
        crate::test_pairing::place(root, &esp, mb)?;
    }

    let img = x.join(format!("{}.img", o.name));
    clear_file(&img)?;
    // At least 65536 KiB: the smallest size where mkfs.fat -F 32 gives a valid FAT32 (>= 65525 clusters at
    // 512 B x 1); larger when the files need it (a debug kernel with full debug info passed 64 MiB in wave 3).
    // A prepared data.img is in the tree already: no room for the kernel to make one.
    let kib = image_kib(dir_bytes(&esp)) + if prepared.is_some() { 0 } else { data_room_kib(&o.config_extra)? };
    run_status(Command::new("mkfs.fat").args(["-F", "32", "-n", "BITSOS", "-C"]).arg(&img).arg(kib.to_string()), "mkfs.fat (image file only)")?;
    let mut mc = Command::new("mcopy");
    mc.args(["-s", "-i"]).arg(&img);
    for e in ["EFI", "BITSOS2"] {
        mc.arg(esp.join(e));
    }
    mc.arg("::/");
    run_status(&mut mc, "mcopy into image")?;
    println!("image:    {} (ESP tree {})", img.display(), esp.display());
    Ok(img)
}

/// Whether the tree file `rel` (`BITSOS2/<tree>/...`) goes into an image: only with V2_STICK_TREES=1 (every tree)
/// or V2_STICK_TREES=<tree>,<tree> (the named ones), i.e. an image made for a stick or by hand. Georg 30.10.:
/// "Programme werden nur noch am Mini PC getestet und nicht mehr in QEMU": the gate's ktest images, every `cargo
/// xtask ktest` and the scenario images carry no program tree (the program tests have the class Program, which
/// QEMU never runs).
fn tree_wanted(rel: &str, env: Option<&str>) -> bool {
    let tree = rel.split('/').nth(1).unwrap_or("");
    match env.map(str::trim) {
        Some("1") => true,
        Some(l) => l.split(',').any(|n| n.trim().eq_ignore_ascii_case(tree)),
        None => false,
    }
}

/// Bytes of every file below `dir`. What cannot be read counts 0, as always (the image may then be too small and
/// mcopy fails); the error is reported.
fn dir_bytes(dir: &Path) -> u64 {
    entries_reported(dir)
        .into_iter()
        .map(|e| match report(e.metadata(), || format!("cannot stat {}", e.path().display())) {
            Some(m) if m.is_dir() => dir_bytes(&e.path()),
            Some(m) => m.len(),
            None => 0,
        })
        .sum()
}

/// Image size in KiB for `content` bytes of files: room for FAT overhead and a second kernel copy (a test
/// generation), never below FAT32's minimum, rounded up to whole MiB.
fn image_kib(content: u64) -> u64 {
    let want = content + content / 4 + (16 << 20);
    (want.div_ceil(1 << 20) * 1024).max(65536)
}

/// A CONFIG line `data_img_mb=N` (N > 0) asks for the data.img V2 makes at its first boot: the stick gets room for it
/// and for the 512 MiB V2 keeps free beside it (fs-ext4 data.rs `KEEP_FREE`), so that /data really comes. Without the
/// line V2's default image (2048 MiB) does not fit and /data is skipped, as always.
fn data_room_kib(config_extra: &[String]) -> Result<u64, String> {
    let Some(v) = config_extra.iter().rev().find_map(|l| l.strip_prefix("data_img_mb=")) else { return Ok(0) };
    let mb: u64 = v.trim().parse().map_err(|_| format!("data_img_mb={v} is no number of MiB"))?;
    Ok(if mb == 0 { 0 } else { (mb + 512 + 64) * 1024 })
}

pub fn cmd_image(root: &Path, mut a: Args) -> Result<(), String> {
    let o = ImageOpts::parse(&mut a)?;
    a.positionals()?;
    make_image(root, &o).map(|_| ())
}

pub fn cmd_build(root: &Path, mut a: Args) -> Result<(), String> {
    let o = BuildOpts::parse(&mut a);
    a.positionals()?;
    build(root, o).map(|_| ())
}

#[cfg(test)]
#[path = "image_tests.rs"]
mod tests;

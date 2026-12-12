//! PM-3 ktest of the program id at execve (`program_id`): a package's file gives its id to BitsOS's own
//! programs, a foreign program keeps its own, a folder named `apps` elsewhere names no package, a package's script
//! counts as the package, a package that names one of BitsOS's own ids gives none. A line MCP's `run` started
//! stays "from MCP" when it takes a package's id, at execve and at the kernel's own start of a package's file, also
//! in the label its sockets carry (SO_PEERSEC, which settingsd, bitspkgd, bitsaccess and init read).
//! QemuOnly: it puts fake packages into `/apps`, which is the real store on a machine.

use crate::{find, spawn, spawn_with, Process, SpawnOptions, MCP_PROGRAM};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use ktest::{kassert, ktest, TestResult};
use policy::ProgramId;

const A: &str = "/apps/pmktest-a";
const B: &str = "/apps/pmktest-b";
const C: &str = "/apps/pmktest-c";
const ELSEWHERE: &str = "/tmp/pmktest/apps/pmktest-a";

fn package(dir: &str, id: u32, elf: &[u8]) -> Result<(), String> {
    let ns = vfs::root_ns();
    ns.mkdir_p(&format!("{dir}/1/bin")).map_err(|e| format!("{dir}: errno {e}"))?;
    ns.create_file(&format!("{dir}/1/bin/sleep"), 0o755, elf.to_vec()).map_err(|e| format!("{dir}/1/bin/sleep: errno {e}"))?;
    ns.create_file(&format!("{dir}/1/bin/run"), 0o755, b"#!/bin/sh\nexec sleep 1\n".to_vec()).map_err(|e| format!("{dir}/1/bin/run: errno {e}"))?;
    ns.create_file(&format!("{dir}/id"), 0o644, format!("{id}\n").into_bytes()).map_err(|e| format!("{dir}/id: errno {e}"))?;
    Ok(())
}

/// What a process is once it took the id `want` (or what it is after 2 s): its program, whether it counts as
/// started by MCP, whether `/proc/bitsos/power` lists it among MCP's processes (init's power-off refusal), and the
/// program id the label of a socket it connects names (`peer::record`, what `usys::label::mcp_run` reads).
struct Seen {
    program: ProgramId,
    mcp: bool,
    listed: bool,
    label_id: Option<u32>,
}

fn watch(p: &Arc<Process>, start: ProgramId, want: ProgramId, what: &str) -> Result<Seen, String> {
    let mut seen = Seen { program: start, mcp: p.mcp, listed: false, label_id: None };
    for _ in 0..200 {
        let Some(now) = find(p.pid) else { break };
        seen.program = now.program;
        seen.mcp = now.mcp;
        if now.program == want {
            seen.listed = mcp_listed(p.pid)?;
            seen.label_id = label_id(&crate::peer::record(&now).label);
            break;
        }
        sched::sleep_ns(10_000_000);
    }
    if p.wait(Some(3_000_000_000)).is_none() {
        p.kill(uapi::ab::signal::SIGKILL);
        return Err(format!("{what} did not end in 3 s"));
    }
    Ok(seen)
}

fn mcp_listed(pid: u32) -> Result<bool, String> {
    let bytes = vfs::root_ns().read_file("/proc/bitsos/power", 4096).map_err(|e| format!("/proc/bitsos/power: errno {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    let line = text.lines().find_map(|l| l.strip_prefix("mcp_run=")).ok_or_else(|| format!("/proc/bitsos/power without mcp_run=: {text:?}"))?;
    Ok(line.split(',').any(|p| p == format!("{pid}")))
}

/// The program id field of a label (`bitsos:program:2:<id>:...`).
fn label_id(label: &[u8]) -> Option<u32> {
    let rest = label.strip_prefix(crate::peer::LABEL.as_bytes())?.strip_prefix(b":")?;
    let end = rest.iter().position(|&b| b == b':')?;
    core::str::from_utf8(&rest[..end]).ok()?.parse().ok()
}

/// `sh -c <cmd>` started as `program`, watched until it took `want`.
fn after_exec(cmd: &str, program: ProgramId, want: ProgramId) -> Result<Seen, String> {
    let p: Arc<Process> = spawn("/bin/sh", &["sh", "-c", cmd], &[], program).map_err(|e| format!("sh: {e}"))?;
    watch(&p, program, want, &format!("sh -c {cmd:?}"))
}

/// A package's file gives its id to BitsOS's own programs at execve, never to a foreign one or from a folder named apps elsewhere.
fn program_at_exec() -> TestResult {
    let elf = crate::read_program(&vfs::root_ns(), "/bin/busybox").map_err(|e| format!("/bin/busybox: {e}"))?;
    let out = (|| -> TestResult {
        package(A, 4242, &elf)?;
        package(B, 4343, &elf)?;
        package(C, 7, &elf)?;
        package(ELSEWHERE, 4444, &elf)?;
        let (sys, a) = (ProgramId::SYSTEM, ProgramId(4242));
        let got = after_exec(&format!("exec {A}/1/bin/sleep 1"), sys, a)?;
        kassert!(got.program == a && !got.mcp && !got.listed, "BitsOS's shell started package a's file: program {} mcp {}", got.program.0, got.mcp);
        kassert!(got.label_id == Some(a.0), "BitsOS's shell at package a's file: its socket label names program {:?}", got.label_id);
        let got = after_exec(&format!("exec {A}/1/bin/run"), ProgramId(2), a)?;
        kassert!(got.program == a, "the console started package a's script: program {}", got.program.0);
        let got = after_exec(&format!("exec {B}/1/bin/sleep 1"), a, ProgramId(4343))?;
        kassert!(got.program == a, "package a started package b's file and became program {}", got.program.0);
        let got = after_exec(&format!("exec {ELSEWHERE}/1/bin/sleep 1"), sys, ProgramId(4444))?;
        kassert!(got.program == sys, "a folder named apps elsewhere named a package: program {}", got.program.0);
        let got = after_exec(&format!("exec {C}/1/bin/sleep 1"), sys, ProgramId(7))?;
        kassert!(got.program == sys, "a package naming BitsOS's own id 7 gave it: program {}", got.program.0);
        // MCP's line takes the package's rules and stays from MCP (the update node, disksetup, power-off).
        let got = after_exec(&format!("exec {A}/1/bin/sleep 1"), MCP_PROGRAM, a)?;
        kassert!(got.program == a, "MCP's shell started package a's file: program {}", got.program.0);
        kassert!(got.mcp && got.listed, "MCP's shell lost its origin at package a's file: mcp {} listed {}", got.mcp, got.listed);
        kassert!(got.label_id == Some(MCP_PROGRAM.0), "MCP's shell at package a's file: its socket label names program {:?}, so services take it for no MCP run", got.label_id);
        let file = format!("{A}/1/bin/sleep");
        let argv = ["sleep", "1"];
        let p = spawn_with(&file, &SpawnOptions::new(&argv, &[], MCP_PROGRAM)).map_err(|e| format!("{file}: {e}"))?;
        let got = watch(&p, MCP_PROGRAM, a, &file)?;
        kassert!(got.program == a, "MCP's run of package a's file directly: program {}", got.program.0);
        kassert!(got.mcp && got.listed, "MCP's run of package a's file directly lost its origin: mcp {} listed {}", got.mcp, got.listed);
        kassert!(got.label_id == Some(MCP_PROGRAM.0), "MCP's run of package a's file directly: its socket label names program {:?}", got.label_id);
        Ok(())
    })();
    let ns = vfs::root_ns();
    for d in [A, B, C, "/tmp/pmktest"] {
        if let Err(e) = ns.remove_tree(d) {
            klog::event!(Warn, "proc", "ktest.cleanup", path = d, errno = e);
        }
    }
    out
}
ktest!("proc.exec.program_id", QemuOnly, program_at_exec);

/// A foreign program reaches only its own program's processes through the ptrace check (process_vm_*, pidfd_getfd,
/// /proc/<pid>/mem): never a BitsOS program of the same uid. Safe: three short sleeps of uid 1000.
fn ptrace_by_program() -> TestResult {
    let start = |program: ProgramId| -> Result<Arc<Process>, String> {
        let mut o = SpawnOptions::new(&["sleep", "2"], &[], program);
        o.uid = 1000;
        spawn_with("/bin/busybox", &o).map_err(|e| format!("sleep: {e}"))
    };
    let own = start(ProgramId::SYSTEM)?;
    let a1 = start(ProgramId(4242))?;
    let a2 = start(ProgramId(4242))?;
    let out = (|| -> TestResult {
        kassert!(!a1.may_ptrace(&own, false) && !a1.may_ptrace(&own, true), "a foreign program may reach a BitsOS program of its uid");
        kassert!(a1.may_ptrace(&a2, false), "two processes of one package may not reach each other");
        kassert!(own.may_ptrace(&a1, false), "a BitsOS program may not reach a foreign one of its uid");
        Ok(())
    })();
    for p in [own, a1, a2] {
        p.kill(uapi::ab::signal::SIGKILL);
        if p.wait(Some(3_000_000_000)).is_none() {
            klog::event!(Warn, "proc", "ktest.cleanup", pid = p.pid; "a killed sleep did not end in 3 s");
        }
    }
    out
}
ktest!("proc.ptrace.program", Safe, ptrace_by_program);

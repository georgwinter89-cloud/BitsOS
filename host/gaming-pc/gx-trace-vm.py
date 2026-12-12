#!/usr/bin/env python3
"""Wave 45, item VM: the GFX 12 client VMs of Linux's load trace of the RX 9070 XT (everything after init:
plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst) as one fixture that `amdgpu::rdna4::vm12`'s host tests replay.

  gx-trace-vm.py <trace-load.txt[.zst]> <fixture.txt>

The RAW trace is read: the decoder (gx-trace-decode.py) drops the `dst:` array that follows each
amdgpu_vm_update_ptes line. A fixture line is `<raw line> <event> <vm> ...` with every number in hex:

  pasid  VM PASID                    amdgpu_pasid_allocated (VM: the next VM job of the same thread)
  freed  - PASID                     amdgpu_pasid_freed
  map    VM START LAST FLAGS         amdgpu_vm_bo_map (pages; FLAGS are the VA ioctl's AMDGPU_VM_PAGE_*)
  unmap  VM START LAST FLAGS         amdgpu_vm_bo_unmap
  update VM SOFFS EOFFS FLAGS        amdgpu_vm_bo_update (a mapping's leaves are written next)
  ptes   VM START END FLAGS INCR DST0 [DST..]   amdgpu_vm_update_ptes; DST.. only when the printed addresses are
                                     not DST0 + i * INCR (at most 32 are printed, amdgpu_vm_pt.c:892)
  set    VM PE ADDR INCR FLAGS COUNT amdgpu_vm_set_ptes (PE: MC address of the first entry)
  job    VM SEQ KIND                 the VM's update job (KIND clear, range, pdes: amdgpu_job.h:49-51)
  done   VM SEQ                      that job's fence signalled (drm_sched_job_done)
  grab   VM RING ID HUB PD NEEDS     amdgpu_vm_grab_id
  flush  VM RING ID HUB PD           amdgpu_vm_flush

A VM is named by its `vm_ctx` (vm->immediate.fence_context). Its page-table updates run as jobs of its own entity;
an update's set_ptes lines are the ones of the same thread before the job is queued, and that job's fence context
is the VM's (learned from the update_ptes lines, which carry vm_ctx). Anything that does not fit stops the run with
one plain line and writes nothing."""
import os, re, subprocess, sys

ME = "host/gaming-pc/gx-trace-vm.py"
TRACE = "plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst"
OUT = "crates/drivers/amdgpu/tests/data/vm12-load.txt"
KINDS = {18446744073709551612: "clear", 18446744073709551613: "range", 18446744073709551614: "pdes"}

LINE = re.compile(r"^\s*(?P<thread>.+?)\s+\[\d+\]\s+\S+\s+[\d.]+:\s+(?P<event>\w+):\s*(?P<rest>.*)$")


def stop(why):
    print(f"gx-trace-vm: {why}", file=sys.stderr)
    sys.exit(1)


def fields(rest):
    return dict(re.findall(r"(\w+)[=:]\s*(0x[0-9a-fA-F]+|[^\s,]+)", rest))


def num(v):
    return int(v, 16) if v.startswith("0x") else int(v, 16) if re.fullmatch(r"[0-9a-fA-F]+", v) else int(v)


def read(path):
    if path.endswith(".zst"):
        out = subprocess.run(["zstd", "-dc", path], stdout=subprocess.PIPE, check=True).stdout
        return out.decode("utf-8", "replace").splitlines()
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read().splitlines()


def main():
    if len(sys.argv) != 3:
        stop("usage: gx-trace-vm.py <trace-load.txt[.zst]> <fixture.txt>")
    lines = read(sys.argv[1])
    events = []  # (raw line, thread, event, fields, dst list)
    i = 0
    while i < len(lines):
        m = LINE.match(lines[i])
        raw = i + 1
        i += 1
        if not m:
            continue
        ev = m.group("event")
        if not (ev.startswith("amdgpu_vm_") or ev.startswith("amdgpu_pasid_") or ev in ("drm_sched_job_queue", "drm_sched_job_done")):
            continue
        if ev in ("amdgpu_vm_bo_cs", "amdgpu_vm_bo_mapping"):
            continue
        rest = m.group("rest")
        dst = None
        if ev == "amdgpu_vm_update_ptes":
            if i >= len(lines) or not lines[i].startswith("{"):
                stop(f"raw line {raw}: update_ptes without its dst line")
            dst = [int(x, 16) for x in lines[i].strip("{}").split(",") if x]
            i += 1
        events.append((raw, m.group("thread"), ev, rest, dst))

    # Pass 1: which job fence context belongs to which vm_ctx (update_ptes lines before the job, same thread).
    ctx_of = {}
    pending = {}
    for raw, thread, ev, rest, dst in events:
        if ev == "amdgpu_vm_update_ptes":
            pending.setdefault(thread, set()).add(int(fields(rest)["vm_ctx"], 16))
        elif ev == "drm_sched_job_queue":
            f = fields(rest)
            if int(f["client_id"]) not in KINDS:
                continue
            ctx = int(f["fence"].split(":")[0])
            for vm in pending.pop(thread, set()):
                if ctx_of.setdefault(ctx, vm) != vm:
                    stop(f"raw line {raw}: fence context {ctx} of two VMs")
    # Pass 2: every event of a thread before its next VM job belongs to that job's VM.
    out = []
    held = {}
    last_vm = {}
    pasid_vm = {}

    def flush_held(thread, vm):
        for raw, line in held.pop(thread, []):
            out.append((raw, line.replace("VM", f"{vm:x}", 1)))

    for raw, thread, ev, rest, dst in events:
        f = fields(rest)
        if ev == "drm_sched_job_queue":
            client = int(f["client_id"])
            if client not in KINDS:
                continue
            ctx, seq = (int(x) for x in f["fence"].split(":"))
            if ctx not in ctx_of:
                stop(f"raw line {raw}: a VM job of fence context {ctx} no update names")
            vm = ctx_of[ctx]
            flush_held(thread, vm)
            last_vm[thread] = vm
            out.append((raw, f"job {vm:x} {seq:x} {KINDS[client]}"))
            continue
        if ev == "drm_sched_job_done":
            ctx, seq = (int(x) for x in re.search(r"fence=(\d+):(\d+)", rest).groups())
            if ctx in ctx_of:
                out.append((raw, f"done {ctx_of[ctx]:x} {seq:x}"))
            continue
        if ev == "amdgpu_pasid_freed":
            out.append((raw, f"freed - {int(f['pasid']):x}"))
            continue
        if ev in ("amdgpu_vm_grab_id", "amdgpu_vm_flush"):
            continue
        if ev == "amdgpu_pasid_allocated":
            line = f"pasid VM {int(f['pasid']):x}"
        elif ev in ("amdgpu_vm_bo_map", "amdgpu_vm_bo_unmap"):
            kind = "map" if ev.endswith("map") and not ev.endswith("unmap") else "unmap"
            line = f"{kind} VM {int(f['start'], 16):x} {int(f['last'], 16):x} {int(f['flags'], 16):x}"
        elif ev == "amdgpu_vm_bo_update":
            line = f"update VM {int(f['soffs'], 16):x} {int(f['eoffs'], 16):x} {int(f['flags'], 16):x}"
        elif ev == "amdgpu_vm_update_ptes":
            start, end, flags = (int(f[k], 16) for k in ("start", "end", "flags"))
            incr = int(f["incr"])
            prog = all(d == dst[0] + k * incr for k, d in enumerate(dst))
            tail = "" if prog else " " + " ".join(f"{d:x}" for d in dst[1:])
            vm = int(f["vm_ctx"], 16)
            out.append((raw, f"ptes {vm:x} {start:x} {end:x} {flags:x} {incr:x} {dst[0]:x}{tail}"))
            continue
        elif ev == "amdgpu_vm_set_ptes":
            line = f"set VM {int(f['pe'], 16):x} {int(f['addr'], 16):x} {int(f['incr']):x} {int(f['flags'], 16):x} {int(f['count']):x}"
            if f.get("immediate") != "0":
                stop(f"raw line {raw}: an immediate update")
        elif ev == "amdgpu_vm_copy_ptes":
            stop(f"raw line {raw}: copy_ptes (scattered system pages) is not in this fixture's form")
        else:
            continue
        held.setdefault(thread, []).append((raw, line))
    for thread in list(held):
        if thread not in last_vm:
            stop(f"thread {thread}: VM events with no VM job")
        flush_held(thread, last_vm[thread])
    # pasid -> vm for the scheduler's lines.
    for raw, line in out:
        p = line.split()
        if p[0] == "pasid":
            pasid_vm[int(p[2], 16)] = int(p[1], 16)
    grabbed = {}
    for raw, thread, ev, rest, dst in events:
        if ev not in ("amdgpu_vm_grab_id", "amdgpu_vm_flush"):
            continue
        f = fields(rest)
        if ev == "amdgpu_vm_grab_id":
            pasid = int(f["pasid"])
            if pasid not in pasid_vm:
                stop(f"raw line {raw}: a grab for pasid {pasid} no VM has")
            needs = int(re.search(r"needs_flush=(\d)", rest).group(1))
            out.append((raw, f"grab {pasid_vm[pasid]:x} {f['ring']} {int(f['id']):x} {int(f['hub']):x} {int(f['pd_addr'], 16):x} {needs:x}"))
            grabbed[thread] = pasid_vm[pasid]
        else:
            # The flush follows its grab on the same worker (amdgpu_vm_flush in amdgpu_ib_schedule).
            if thread not in grabbed:
                stop(f"raw line {raw}: a flush with no grab before it on its worker")
            out.append((raw, f"flush {grabbed[thread]:x} {f['ring']} {int(f['id']):x} {int(f['hub']):x} {int(f['pd_addr'], 16):x}"))
    out.sort()
    head = (f"# GFX 12 client VMs of Linux's load trace ({TRACE}, raw lines) by {ME}; regenerate: python3 {ME} {TRACE} {OUT}\n"
            "# <raw line> <event> <vm> ...: the events in the generator's docstring, numbers in hex\n")
    tmp = sys.argv[2] + ".tmp"
    os.makedirs(os.path.dirname(os.path.abspath(sys.argv[2])), exist_ok=True)
    with open(tmp, "w") as f:
        f.write(head)
        for raw, line in out:
            f.write(f"{raw} {line}\n")
    os.replace(tmp, sys.argv[2])


if __name__ == "__main__":
    main()

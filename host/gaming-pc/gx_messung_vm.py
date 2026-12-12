"""The section-7 checks of the GFX 12 client VM (wave 45, item VM: amdgpu_fmt::vm12, rdna4::vm12, rdna4::fakevm12) for
gx-messung-eval.py. No stage of the measurement run gives a client VMID anything: every row is not measurable from
its protocol, and each says what will measure it."""

from gx_messung_help import nm

NONE = "no stage of the run touches a client VMID (the client VM is reached by tests only until wave 46)"

CHECKS = {
    "vm-cpu-tables": nm(f"{NONE}; the first job of the desktop does"),
    "vm-ring-regs": nm(f"{NONE}; a job's VM flush on the card does"),
    "vm-fault-status": nm(f"{NONE}; and only a fault of a client VMID shows its status"),
    "vm-pasid-lut": nm(f"{NONE}; and only a fault of a client VMID shows its PASID"),
    "vm-root-leaf": nm("never tried: no mapping of 512 GiB is made"),
    "vm-huge-unaligned": nm("nothing to measure for BitsOS: its own tables hold no such leaf; only Linux's mapping depends on it"),
    "vm-mes-inv": nm("never sent: no caller flushes a PASID through MES"),
    "vm-mm-ack": nm("never tried: no client VMID is flushed on MMHUB by the CPU"),
    "vm-tlb-invalid": nm(f"{NONE}; a job that touches a page mapped after its own flush will"),
}

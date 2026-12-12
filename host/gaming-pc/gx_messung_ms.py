"""The section-7 checks of Mesa's first day on the card (wave 47, MS: plan/spec/gpu-rdna4.md, "Mesa's first day"),
for gx-messung-eval.py. Mesa runs on the card only once the boot wiring started the backend and bitscomp or a
program opens the node, which the measurement run never does: each says so and names the round that checks it."""

from gx_messung_help import nm

LATER = "Mesa reaches the card only on the first desktop round after wave 47; "

CHECKS = {
    "ms-vram-map": nm(LATER + "eglinfo -B names radeonsi on the card and the log has no drm gem.no_mapping, no device.bad_page and no SIGBUS of a Mesa program"),
    "ms-ib-gtt": nm(LATER + "peglgears and bitscomp run their jobs to the end: no rdna4.job.queue_stopped and no fence past Linux's 2 s"),
    "pm4-client-state": nm(LATER + "radeonsi's first jobs end without rdna4.job.queue_stopped \"Illegal opcode in command stream\" or \"Illegal register access in command stream\""),
    "ms-copy-data": nm(LATER + "a program with queries (bitscomp's timing, a game's) ends its jobs without rdna4.job.queue_stopped"),
    "ip-count": nm(LATER + "the round's eglinfo under drmtrace shows HW_IP_COUNT 1, 1, 2 and 1, 1, 1 for VCN and JPEG, EINVAL for the others, and no CS with IP 2; a CachyOS capture of the same queries holds Linux's beside it"),
    "ms-no-shader": nm(LATER + "bitscomp's picture appears on the card's screen and peglgears reports frames"),
    "ms-ioctl-73": nm(LATER + "the desktop's log has no drm ioctl.unsupported and no ioctl.invalid of an amdgpu number"),
    "ms-gem-va-73": nm(LATER + "a drmtrace of the desktop's programs shows GEM_VA's fields after the first 40 bytes all zero"),
    "ms-cs-shape": nm(LATER + "the job half's per-ring counts after a desktop session (describe) show compute jobs ended as well as gfx ones"),
}

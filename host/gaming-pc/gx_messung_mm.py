"""The section-7 checks of the card's memory for the desktop (wave 45, MM: plan/spec/gpu-rdna4.md, "The card's
memory for the desktop"), for gx-messung-eval.py. The heap is not on the card before the boot wiring (wave 47), so
the measurement run reaches none of them: each says so and names the round that checks it."""

from gx_messung_help import nm

LATER = "the heap runs on the card only from wave 47's boot wiring; "

CHECKS = {
    "scanout-b": nm(LATER + "the first flip round shows the picture flip between the firmware's picture and the second buffer"),
    "info-pinned": nm(LATER + "the first desktop round compares INFO's VRAM_GTT and MEMORY answers with the heap's record"),
    "window-back": nm("nothing to check: the window stays kept for the whole boot"),
    "fragmentation": nm(LATER + "a long desktop session counts the refused VRAM objects (rdna4.vram.full, hw.heap_full)"),
    "bar0-windows": nm(LATER + "the first desktop round counts the slabs (hw.slab) and finds no rdna4.vram.map_failed"),
    "bar0-type": nm(LATER + "the first desktop round shows no refused map (rdna4.vram.map_refused) and no fault of a page the CPU mapped"),
    "hdp-after-clear": nm(LATER + "the first Mesa job reads back a cleared buffer, and the CPU one the GPU wrote"),
    "bar0-full": nm(LATER + "the first desktop round shows no rdna4.vram.bar_small line (BAR0 16 GiB over 16304 MiB of VRAM)"),
    "dcc-align": nm(LATER + "the first desktop round shows kwin's DCC buffers whole"),
}

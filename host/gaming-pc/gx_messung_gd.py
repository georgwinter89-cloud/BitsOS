"""The section-7 checks of the card's backend and node (wave 46, GD: plan/spec/gpu-rdna4.md, "The backend and the
node"), for gx-messung-eval.py. The backend is not on the card before the boot wiring (wave 47), so the measurement
run reaches none of them: each says so and names the round that checks it."""

from gx_messung_help import nm

LATER = "the backend runs on the card only from wave 47's boot wiring; "

CHECKS = {
    "info-vcn": nm(LATER + "the first desktop round reads HW_IP_INFO of VCN_ENC and JPEG (0 rings) and Mesa starts without video"),
    "info-fw-psp": nm(LATER + "the first desktop round reads FW_VERSION of SOS, ASD and the applications (0/0) beside Linux's amdgpu_firmware_info"),
    "info-pcie": nm(LATER + "the first desktop round compares DEV_INFO's PCIe generation and width with Linux's (5, 8) and the link the PCI scan shows"),
    "info-vbios": nm(LATER + "the first desktop round reads VBIOS_SIZE and VBIOS_INFO (0, the part number only) beside Linux's VFCT answer"),
    "info-clocks": nm(LATER + "the boot's backend line and DEV_INFO show 500 to 2400 MHz and 96 to 1258 MHz as Linux's"),
    "sensor-pstate": nm(LATER + "SENSOR's stable and peak pstates read 1660/1258 and 2400/1258 MHz as Linux's amdgpu_pm_info"),
    "sensor-lock": nm(LATER + "sensors read under load (hwmon, INFO) show no rdna4.sensor_failed and no stall of the IH thread, at most one transfer per millisecond"),
    "uc-coherent": nm(LATER + "Mesa's first COHERENT buffer reads back what the CPU and the card wrote"),
    "dma-buf-vram": nm(LATER + "nothing on the first desktop exports a VRAM object to another device; a later round with a second GPU does"),
    "scanout-import": nm(LATER + "the first flip round with Mesa shows bitscomp's picture in fbdev's windows"),
    "sys-page-owned": nm(LATER + "the first desktop round shows no rdna4.vm_update_failed with EFAULT for Mesa's GTT and userptr objects"),
}

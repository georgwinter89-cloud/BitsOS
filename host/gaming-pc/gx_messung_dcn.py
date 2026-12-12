"""The section-7 checks of the display take-over (wave 45, DR), for gx-messung-eval.py. The measurement run does not
carry the display look (its protocol stays as it is). Before the first stage only the start's look reads (wave 47's
boot: `Report::display_before`, and after the last stage `display_after`); the `gpu` tool's look reads only once a
stage call of the boot made the card's kept mappings (before that it answers `livedcn::NO_OWNER`). The round after
wave 47 (the card started at boot) asks them."""

from gx_messung_help import nm

ASK = "not the measurement run; the round after wave 47 asks it"
START = "the start's display look (`Report::display_before`, the boot of wave 47) reads it, " + ASK
AFTER = "the `gpu` tool's display look after a stage call reads it, " + ASK

CHECKS = {
    "display-evidence": nm(START + " (before the first stage, against linuxseq/dcn/lit.txt)"),
    "display-surface": nm(START + " (plane0's address against the GOP's offset)"),
    "display-rate": nm(START + " (crtc0's totals and DTO; `display_after` and the `gpu` tool's look after a stage call read them too)"),
    "display-path": nm(START + " (the encoder, dsc and hpo lines)"),
    "display-dmub": nm(START + " (before the first stage); " + AFTER + " (after the stage call fwrest)"),
    "display-survives": nm(AFTER + " (after the stage calls fw, fwrest and pmfw); the start's `display_after` at the chain's end"),
    "display-reads": nm(START + " (no all-ones answer, the gated blocks named; `display_after` and the `gpu` tool's look after a stage call read the same registers)"),
}

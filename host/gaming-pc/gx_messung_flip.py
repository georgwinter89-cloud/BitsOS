"""The section-7 checks of the flip on the firmware's mode (wave 46, DF), for gx-messung-eval.py. The measurement run
does not flip (its protocol stays as it is); the first flips on the card come with wave 47's boot (`cardflip::attach`
after the chain), so the round after wave 47 asks every row."""

from gx_messung_help import nm

ASK = "not the measurement run; the round after wave 47 asks it"

CHECKS = {
    "flip-lock": nm("the first flips at boot (A0 to A1 and back, `flip_test::pace`), " + ASK),
    "flip-surface": nm("the start's look (the plane lines) and `cardflip::attach`'s answer, " + ASK),
    "flip-crc": nm("`Dcn401::crc_read` (expected off); Georg decides whether the CRC may be switched on, " + ASK),
    "flip-hdp": nm("a pattern drawn into scanout B and flipped, seen on the screen, " + ASK),
    "flip-trigger": nm("the pace line's frame period during the flips, " + ASK),
}

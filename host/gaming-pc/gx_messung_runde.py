"""Wave 47 (RD): the section-7 rows of the first desktop round for gx-messung-eval.py. The measurement run makes none
of them (no flip, no node, no check of the copy engine); the round's own evaluator (gx-runde-eval.py) judges them
from the round's MCP answers."""

from gx_messung_help import nm

ROUND = "not the measurement run; the round after wave 47 checks it (gx-runde-eval.py)"

CHECKS = {
    "round-between-looks": nm("the start at boot's looks after fw, fwrest, pmfw and dmub, " + ROUND),
    "round-picture": nm("the test picture flipped in and back (gpu_picture), " + ROUND),
    "round-copycheck": nm("the copy engine asked to write GRBM_SCRATCH_REG7 (gpu_copycheck), " + ROUND),
}

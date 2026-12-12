//! Host tests of the jump's last decision after the quiesce (`tool::after_sweep`).

use crate::tool::{AfterSweep, Sweep, after_sweep};

/// R-2: the copy may land on a stopped driver's old DMA buffer, so a sweep that had to skip an access (bus
/// master possibly still on) never ends in the jump; switched-off and refused functions do not stop it.
#[test]
fn a_sweep_that_skipped_an_access_resets_instead_of_jumping() {
    assert_eq!(after_sweep(&Sweep::default()), AfterSweep::Jump, "nothing left on");
    assert_eq!(after_sweep(&Sweep { left_on: 3, refused: 2, incomplete: 0 }), AfterSweep::Jump, "switched off now, or never ours");
    assert_eq!(after_sweep(&Sweep { left_on: 3, refused: 0, incomplete: 1 }), AfterSweep::Reset, "one function unknown");
}

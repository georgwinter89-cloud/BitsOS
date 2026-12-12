//! The state of a driven device as igc, virtio-net and xhci keep it: one `AtomicU8` holding a `RunState`, read
//! back with `from_u8` (rtl8126 has a fifth state and keeps its own type).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RunState {
    Down = 0,
    Running = 1,
    /// Stopped by `Quiesce` (Reload, reboot, panic): stays stopped until the driver's `restart` is called.
    Quiesced = 2,
    /// Bring-up or the running device failed. What follows is the driver's: it retries with back-off or parks the
    /// device with a reason, as its re-export of this type says.
    Failed = 3,
}

impl RunState {
    pub fn as_str(self) -> &'static str {
        match self {
            RunState::Down => "down",
            RunState::Running => "running",
            RunState::Quiesced => "quiesced",
            RunState::Failed => "failed",
        }
    }
    /// The state a stored byte names; a byte no state has reads as `Down`, as each driver read it before.
    pub fn from_u8(v: u8) -> RunState {
        match v {
            1 => RunState::Running,
            2 => RunState::Quiesced,
            3 => RunState::Failed,
            _ => RunState::Down,
        }
    }
}

//! B6 events: one line per state change, error or fallback, to `/dev/kmsg` (the kernel's `user kmsg` event) and
//! stderr (`svcevents`, through settingsd); tests capture them instead.

pub use settingsd::events::{Events, Level, q};

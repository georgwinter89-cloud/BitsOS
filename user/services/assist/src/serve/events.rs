//! B6 events of the service: one line per state change, refusal or failure, `assist serve.<name> ...`, on stderr
//! (bitscomp starts this mode and its stderr is the journal's: a program of uid 1000 cannot write /dev/kmsg
//! itself) and to /dev/kmsg where that opens (`svcevents`, through settingsd). Never a word of the conversation,
//! never a key. Tests capture them.

pub use settingsd::events::{Events, Level, q};

//! B6 events of an action service (`svcevents`: one line per state change, error, retry, timeout or fallback, to
//! `/dev/kmsg` and stderr; tests capture them instead).

pub use svcevents::{Events, Level};

/// A field value, quoted when it holds spaces, `=` or quotes, and cut to 200 characters (an event stays one line):
/// unlike `svcevents::q`, an action's arguments come from a model and may be any length.
pub fn q(s: &str) -> String {
    let s: String = s.chars().take(200).collect();
    if s.is_empty() || s.contains([' ', '=', '"']) { format!("{s:?}") } else { s }
}

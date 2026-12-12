//! Field filters on a record's `key=value ...` text (RB-7a, MCP `events`): the crate `fieldfilter`, which the
//! journal bitsjournal reads its filters with too.

pub use fieldfilter::{FieldFilter, value_of};

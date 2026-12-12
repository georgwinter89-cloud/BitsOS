//! PM's constants: numbers the kernel and permd share.

/// The asks queued for permd's listening session at most: fanotify's default for a group's queue
/// (`FANOTIFY_DEFAULT_MAX_EVENTS`, linux-7.3.1/include/linux/fanotify.h). The kernel drops and counts an ask line past
/// it (`policy_mcp::asks`); permd holds as many on their way to Georg, then its reader waits.
pub const ASKS_MAX: usize = 16384;

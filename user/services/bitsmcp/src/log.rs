//! Lines into the kernel log (`/dev/kmsg`, opened once before the seccomp filter closes the file system), else
//! stderr. The kernel's events of the gate are the journal's record of each call; these lines say what the
//! service itself did (start, refusals of tools it does not offer, errors).

static LOG: svcevents::Lines = svcevents::Lines::new("bitsmcp");

/// Opens /dev/kmsg for later lines (false: the lines go to stderr: a host run, a kernel without it).
pub fn open() -> bool {
    LOG.open()
}

pub fn info(msg: &str) {
    LOG.info(msg);
}

pub fn warn(msg: &str) {
    LOG.warn(msg);
}

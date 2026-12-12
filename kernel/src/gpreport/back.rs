//! W65-4: the report page came back after a question on the console (`console::report_page::back`). A pairing's
//! new row cannot be read at that moment: bitsmcp writes the desk's key only after the answer, and the question
//! gives the page back before it answers. So the page asks the pairing's reader again, a moment after each read,
//! shows each row it has not held yet (the reader's held row: `gp_report::pairing::merge`), and stops once
//! [`gp_report::pairing::FOLLOW_QUIET`] reads in a row brought nothing new (`gp_report::pairing::Follow`,
//! host-tested); a read the reader does not give ends it once the page ended for good. Without the MCP service
//! there is no pairing row and nothing to follow.

use super::pairing;
use gp_report::pairing::{Follow, FollowStep};
use gp_report::rows::PAIRING_ROW;

/// After a read, the next is asked this long later: bitsmcp's write of the key is quick, and the reader's own
/// reads of the boot volume stay few.
const AGAIN_MS: u64 = 1000;

enum Wait {
    /// A read was asked when `reads` were done; the next one done is fresh enough.
    Read { reads: u64 },
    /// The next read is asked at this time (ns).
    Pause { until: u64 },
}

pub(super) struct Back {
    follow: Follow,
    wait: Wait,
    reads: u32,
    shown: bool,
}

impl Back {
    /// The page came back holding `cur`: a fresh read is asked. None when `cur` has no pairing row (no MCP service
    /// this boot).
    pub(super) fn start(cur: &gp_report::Report) -> Option<Back> {
        let row = cur.rows.iter().find(|r| r.text.starts_with(PAIRING_ROW))?.text.clone();
        let reads = pairing::reads();
        pairing::ask();
        Some(Back { follow: Follow::new(row), wait: Wait::Read { reads }, reads: 0, shown: false })
    }

    /// One look of the report thread. `Show`: `cur`'s pairing row was renewed (the page and MCP's text show it, the
    /// file takes it). `page`: the page is up or a question hides it (`console::report_page::kept`).
    pub(super) fn look(&mut self, cur: &mut gp_report::Report, page: bool) -> FollowStep {
        let now = time::now_ns();
        let step = match self.wait {
            Wait::Pause { until } if now >= until => {
                self.wait = Wait::Read { reads: pairing::reads() };
                pairing::ask();
                return FollowStep::Again;
            }
            Wait::Pause { .. } => return FollowStep::Again,
            Wait::Read { reads } if pairing::reads() == reads => self.follow.unread(page),
            Wait::Read { .. } => {
                self.reads += 1;
                self.wait = Wait::Pause { until: now + AGAIN_MS * 1_000_000 };
                let row = pairing::last();
                let step = self.follow.read(&row);
                if step == FollowStep::Show {
                    cur.renew(PAIRING_ROW, &row);
                    self.shown = true;
                    klog::event!(Info, "kernel", "gp.report.pairing_shown", reads = self.reads; "the page back after a question shows the pairing's new row");
                }
                step
            }
        };
        if step == FollowStep::Done {
            klog::event!(Info, "kernel", "gp.report.back_done", reads = self.reads, shown = self.shown, page = page);
        }
        step
    }
}

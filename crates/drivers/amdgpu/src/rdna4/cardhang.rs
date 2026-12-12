//! Wave 47 (BW, HG): Georg's hang rule end to end (DECISIONS 20.11.2026: the picture is gone, one plain line, the
//! PC needs a restart). The job half raises the owner's flag on its own thread under its locks (`jobround`'s
//! `give_up`, Linux's `amdgpu_job_timedout`, amdgpu_job.c:88), where nothing may draw or wait; so a thread of its
//! own, started once the runtime stands, sleeps until the flag is up (`Hang::wait_lost`) and then, once:
//!
//! 1. shuts the flip's door (`Show::shut`): no frame goes through the card's pair any more, so what the console
//!    draws from here on lands in its own buffer, the firmware's picture;
//! 2. writes `hang::CONSOLE_LINE` into the text console (`Show::console`): it ends a boot screen still up, and while
//!    bitscomp holds the screen the line is there when bitscomp leaves (it ends by itself on the lost card: a new
//!    open of the node answers ENODEV, its `gpu_watch`). The line comes before the picture, so a flip call that
//!    does not leave cannot keep it from the console and the journal;
//! 3. gives the picture back (`Show::picture`): once the calls inside the pair left, the firmware's picture with the
//!    line is shown again (row `hang-picture`, Georg decides: a display write to a hung card).
//!
//! The journal has the flag's own Error line (`rdna4.lost`); the `gpu` tool and `gx_bringup {"until":"boot"}` say it
//! through `cardboot::answer`. Nothing resets, nothing is switched off: the IH thread and the thermal taker go on
//! (Linux's `amdgpu_device_halt`, amdgpu_device.c:6567-6600, would disable the interrupts).

use super::hang::{CONSOLE_LINE, Hang};
use alloc::format;
use alloc::string::String;

/// What the hang shows.
pub trait Show: Sync {
    /// No frame goes through the flip any more (at once).
    fn shut(&self);
    /// The calls inside the flip gone and the firmware's picture shown again; Err: what could not be done.
    fn picture(&self) -> Result<(), String>;
    /// One plain line on the text console.
    fn console(&self, line: &str);
}

/// The card's: its flip pair (`flipoff`) and the console (`console::bootscreen::fallback`).
pub struct Live;

impl Show for Live {
    fn shut(&self) {
        super::flipoff::ENGINE.shut();
    }
    fn picture(&self) -> Result<(), String> {
        super::flipoff::give_up()
    }
    fn console(&self, line: &str) {
        console::bootscreen::fallback("card-hang", &format!("\n{line}\n"));
    }
}

pub static LIVE: Live = Live;

/// What the thread does once the card hung (its own function, so a test can run it on a flag already up).
pub fn shown(card: usize, show: &dyn Show) {
    show.shut();
    show.console(CONSOLE_LINE);
    match show.picture() {
        Ok(()) => klog::event!(Error, "gx", "rdna4.hang_shown", card = card; "the card hung: the firmware's picture is shown again with the console's line; restart the PC"),
        Err(why) => klog::event!(Error, "gx", "rdna4.hang_shown", card = card, picture = why.as_str(); "the card hung: the console has its line; the picture could not be given back"),
    }
}

/// The hang's thread for card `card`, started once its runtime stands (`cardup`): it waits for `hang` and ends
/// after `shown`. A card that never hangs keeps it asleep for the boot.
pub fn watch(hang: &'static Hang, card: usize, show: &'static dyn Show) -> Result<(), String> {
    sched::spawn("amdgpu-rdna4-hang", sched::Class::Normal, move || {
        hang.wait_lost();
        shown(card, show);
    })
    .map(|_| ())
    .map_err(|e| format!("the hang's thread: {e:?}"))
}

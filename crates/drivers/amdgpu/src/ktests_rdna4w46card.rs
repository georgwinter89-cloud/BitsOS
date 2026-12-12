//! Wave 46, IN: the rig of the joins of GD and JB (`ktests_rdna4w46`): GD's backend over the booted fake card
//! (`ktests_rdna4gd::rig`: the runtime of `cardrt::make` over the model as the card's mappings) with JB's job half
//! started over the same model (`jobfake::FakeCard`) and handed to the backend (`CardGpu::start_jobs`), its hooks
//! and the runtime's in `ihhooks::HOOKS` under the rig's key, its hang flag the backend's (`Bars::hang`).

use crate::ktests_rdna4gd::{Rig, rig};
use crate::ktests_rdna4join::regs;
use crate::rdna4::cardrt::{self, CardRt};
use crate::rdna4::ihhooks::HOOKS;
use crate::rdna4::jobfake::FakeCard;
use crate::rdna4::jobhalf::{Held, JobHalf};
use crate::rdna4::jobstart::{self, Start};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// GD's rig with JB's job half behind its backend.
pub(crate) struct Joined {
    pub r: Rig,
    pub half: Arc<JobHalf<'static>>,
    pub card: &'static FakeCard<'static>,
    /// The job rungs' lines of the start.
    pub lines: Vec<String>,
}

/// The booted fake under `key` (unique among the tests: `HOOKS` keeps what is registered under it), its backend,
/// and the job half started in the order of wave 47's `cardnode::start`: INFO's facts (GD's rig), then the rings out
/// of the session, the hooks, the rungs.
pub(crate) fn joined(key: u8) -> Result<Box<Joined>, String> {
    joined_to(rig(key)?)
}

/// `joined` over a rig already made (`ktests_rdna4ms`: one whose VRAM objects programs map).
#[inline(never)]
pub(crate) fn joined_to(mut r: Rig) -> Result<Box<Joined>, String> {
    let (n, hdp) = regs(&r.c.fake.att)?;
    // The job half borrows the runtime for as long as the card runs: the kernel keeps it for the boot in the owner.
    let rt: &'static CardRt = Box::leak(Box::new(r.gpu.io().rt.clone()));
    cardrt::register(rt, r.c.key, &HOOKS);
    let parts = jobstart::take(&mut r.c.fake.s)?;
    let ih = r.c.fake.s.nb.ih.take().ok_or("no IH in the session")?;
    let l = r.c.fake.s.layout.clone().ok_or("no layout")?;
    let card: &'static FakeCard<'static> = Box::leak(Box::new(FakeCard::new(r.bars, l.mc_base, ih, n.clone(), &HOOKS, r.c.key)));
    let s = Start { rt, card: Box::new(card), hang: &r.bars.hang, index: 0, n, hdp, table: &HOOKS, key: r.c.key };
    let (half, lines) = jobstart::start(parts, s).map_err(|(e, lines)| format!("{e}\n{}", lines.join("\n")))?;
    let half = Arc::new(half);
    r.gpu.start_jobs(half.clone()).map_err(|e| format!("start_jobs: {e}"))?;
    Ok(Box::new(Joined { r, half, card, lines }))
}

impl Joined {
    /// The job half out of the backend and stopped: what the card may still run.
    pub(crate) fn stop(&self) -> Held {
        drop(self.r.gpu.stop_jobs());
        self.half.stop()
    }

    /// The model, for a test's look or change.
    pub(crate) fn model<R>(&self, f: impl FnOnce(&mut crate::rdna4::fakemodel::Model) -> R) -> Result<R, String> {
        self.r.bars.lend(f)
    }
}

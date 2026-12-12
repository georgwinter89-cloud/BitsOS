//! Wave 46, IN's join of GD and JB: the job half behind the backend's `CardJobs`, so `GpuDevice::submit` and `kick`
//! reach `JobHalf::submit` and `kick`. The job half finds each job's VM as GD's `CardGpuVm` (`jobvm::vm_of`) and
//! holds it through `CardGpuVm::job` while the card may run the job (`jobring::OnRing::vm`).
//!
//! Reached by the ktests `gx.rdna4.w46.*` and by `cardnode::start`, which nothing calls before wave 47 (BW;
//! plan/CONTRACTS.md 7a).

use super::cardgpu::CardJobs;
use super::jobhalf::JobHalf;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;
use drm::job::Submission;
use vfs::Errno;

impl CardJobs for JobHalf<'static> {
    /// `JobHalf::submit` ends the submission's fences itself when it refuses, as `CardJobs` asks.
    fn submit(&self, sub: Submission) -> Result<(), Errno> {
        JobHalf::submit(self, sub)
    }
    fn kick(&self) {
        JobHalf::kick(self)
    }
    fn describe(&self) -> Vec<String> {
        let s = &self.shared;
        let mut v = JobHalf::describe(self);
        v.push(alloc::format!(
            "jobs: {} rounds, {} jobs done, {} faults, lost {}, vram lost {}",
            s.rounds.load(Ordering::Relaxed),
            s.jobs_done.load(Ordering::Relaxed),
            s.faults.load(Ordering::Relaxed),
            s.lost.load(Ordering::Acquire),
            s.vram_lost.load(Ordering::Relaxed)
        ));
        v
    }
}

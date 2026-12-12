//! Wave 47 (RD): the copy-engine check (`copycheck`) on a card's backend: the register read and the restore through
//! the backend's BAR5, the job as a program's copy job would run, in a VM of the kernel's own with one page of VRAM
//! holding its IB, handed straight to the job half (`CardGpu::jobs`), so `CardGpu::submit`'s refusal of a program's
//! copy job stays as it is. The wait for the job's end is the caller's: on the card a sleep on its fence past the
//! job half's 2 s timeout (`jobring::TIMEOUT_US`), in the ktest rounds of the job half with the model's clock.
//!
//! A hung card keeps what the job reached (the page and the VM) for the boot, as the job half keeps a held job's.

use super::cardgpu::CardGpu;
use super::copycheck::{Ended, OneReg, Probe, Target};
use super::vramheap::Use;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use amdgpu_fmt::pte12::{BoFlags, Place, uapi};
use amdgpu_fmt::vm12::Backing;
use core::sync::atomic::AtomicBool;
use drm::fence::{self, Fence};
use drm::gpu::GpuVm;
use drm::job::{Entity, Job, JobIb, ResetSnaps, SchedPriority, Submission};
use drm::uapi::AMDGPU_HW_IP_DMA;
use rdna4_core::pte12::PAGE;

/// Where the check's IB lies in its VM, and its page.
pub const VA: u64 = 0x1_0000_0000;

/// How long the card's caller waits for the job beyond the job half's timeout.
pub const WAIT_PAST_TIMEOUT_NS: u64 = 1_000_000_000;

pub struct LiveProbe<'a> {
    pub gpu: &'a CardGpu,
    /// Waits for the job's end; true once its fence signalled.
    pub wait: &'a dyn Fn(&Arc<Fence>) -> bool,
}

impl Probe for LiveProbe<'_> {
    fn read(&mut self, t: Target) -> Option<u32> {
        self.gpu.io().bars.regs().read32(t.byte())
    }

    fn run(&mut self, ib: &[u32]) -> Result<Ended, String> {
        // The IB lies in its one page: a longer one would be written past it into the heap's next object.
        let len_dw = u32::try_from(ib.len()).ok().filter(|n| u64::from(*n) * 4 <= PAGE).ok_or_else(|| format!("the IB of {} dwords does not fit its page", ib.len()))?;
        let jobs = self.gpu.jobs().ok_or("the backend has no job half")?;
        let io = self.gpu.io();
        let rt = &io.rt;
        let (handle, data) = rt.mem.heap.lock().create("copy check", PAGE, PAGE, Use::Kernel).map_err(|e| format!("a page of VRAM: {e:?}"))?;
        let vm = match self.gpu.new_vm(0) {
            Ok(vm) => vm,
            Err(e) => {
                rt.mem.heap.lock().release(handle);
                return Err(format!("a VM: errno {e}"));
            }
        };
        let flags = uapi::PAGE_READABLE | uapi::PAGE_EXECUTABLE;
        let bytes: Vec<u8> = ib.iter().flat_map(|d| d.to_le_bytes()).collect();
        let placed = io.with_hw(|hw| {
            let mapped = rt.vms.lock().map(hw, vm.pasid(), VA, PAGE, Backing::Vram(alloc::vec![(data.start, 1)]), Place::Vram { bus_cached: false }, BoFlags::default(), flags).map_err(|e| format!("the map: {e:?}"))?;
            let written = hw.mem_write(io.mc_base + data.start, &bytes);
            hw.store_barrier();
            // The CPU's write reaches the card through HDP: the flush makes it the card's (the backend's rule).
            if !(written && hw.reg_write(io.flush.hdp, 0)) {
                return Err(String::from("the IB did not reach VRAM"));
            }
            Ok(mapped)
        });
        if let Err(e) = placed {
            drop(vm);
            rt.mem.heap.lock().release(handle);
            return Err(e);
        }
        let entity = Entity::new(AMDGPU_HW_IP_DMA, 0, SchedPriority::Normal, Arc::new(AtomicBool::new(false)), Arc::new(ResetSnaps::new(0)));
        let c = fence::context_alloc(2);
        let finished = Fence::new(c + 1, 1, "amdgpu", "copycheck");
        let job = Job { entity, ibs: alloc::vec![JobIb { va: VA, len_dw, flags: 0 }], shadow: None, scheduled: Fence::new(c, 1, "amdgpu", "copycheck"), finished: finished.clone() };
        let gvm: Arc<dyn GpuVm> = vm.clone();
        let sub = Submission { jobs: alloc::vec![job], vm: gvm, deps: Vec::new(), user_fence: None, bos: Vec::new(), generation: 0 };
        let submitted = jobs.submit(sub);
        jobs.kick();
        let ended = match submitted {
            Err(e) => Err(format!("the job half refused the job: errno {e}")),
            Ok(()) => {
                let done = (self.wait)(&finished);
                Ok(if io.bars.hang().is_lost() {
                    Ended::Hung
                } else if !done {
                    Ended::Open
                } else {
                    match fence::status(&finished) {
                        1 => Ended::Ran,
                        e => Ended::Error(-e),
                    }
                })
            }
        };
        if matches!(ended, Ok(Ended::Hung | Ended::Open)) {
            // The engine may still read the page: it stays for the boot.
            core::mem::forget(vm);
            return ended;
        }
        let unmapped = io.with_hw(|hw| rt.vms.lock().unmap(hw, vm.pasid(), VA).map(drop).map_err(|e| format!("{e:?}")));
        drop(vm);
        if !rt.mem.heap.lock().release(handle) {
            klog::event!(Error, "gx", "rdna4.copycheck_page_kept", handle = handle; "the check's page was not in the heap any more");
        }
        unmapped.map_err(|e| format!("the unmap after the job: {e}")).and(ended)
    }

    fn restore(&mut self, t: Target, value: u32) -> Result<(), String> {
        OneReg { io: self.gpu.io().bars.regs() }.write(t, value)
    }
}

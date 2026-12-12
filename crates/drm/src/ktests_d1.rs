//! RV-7 (audit D1) in the kernel: memory a program sizes in an ioctl is taken without the OOM killer. A CS whose
//! chunk data (kvmalloc's class, up to INT_MAX each) adds up to more than the machine has answers ENOMEM, and the
//! killer is never asked: before RV-7 such a reservation went the never-failing way and killed other programs.
//! QEMU only: it holds nearly all memory for a moment.

use crate::file::MinorKind;
use crate::ktests::{with_dev, Dev, KMem, BASE, KERNEL};
use crate::ktests_dr6::put;
use crate::node::open_device;
use crate::uapi::*;
use crate::wire::Wire;
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;
use ktest::{kassert, ktest, TestResult};
use linux::errno::*;
use vfs::sys::UserMem;

/// Program memory that reads zeros for `len` bytes from `WIDE` (the chunks' data), the arguments in `args`.
struct Zeros {
    args: KMem,
    len: u64,
}

const WIDE: u64 = 0x10_0000_0000;

impl UserMem for Zeros {
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
        if addr >= WIDE && addr - WIDE + buf.len() as u64 <= self.len {
            buf.fill(0);
            return true;
        }
        self.args.read(addr, buf)
    }
    fn write(&self, addr: u64, data: &[u8]) -> bool {
        self.args.write(addr, data)
    }
    fn read_cstr(&self, _addr: u64, _max: usize) -> Result<Vec<u8>, vfs::Errno> {
        Err(EFAULT)
    }
}

fn no_oom_for_program_sized_chunks() -> TestResult {
    with_dev!(d, {
        let total = mm_core::frames().ok_or("no frame allocator")?.stats().total_bytes;
        // Each chunk within kvmalloc's INT_MAX and below all memory (so the never-failing way would take it), all
        // of them together more than the machine has.
        let each = (total / 2).min(i32::MAX as u64) & !3;
        let n = (total / each + 2) as usize;
        let m = Zeros { args: KMem::new(4096), len: each };
        let f = open_device(d.dev.clone(), MinorKind::Render, false).map_err(|e| format!("open: errno {e}"))?;
        let mut c = drm_amdgpu_ctx::ZERO;
        c.set_in(&drm_amdgpu_ctx_in { op: AMDGPU_CTX_OP_ALLOC_CTX, flags: 0, ctx_id: 0, priority: 0 });
        put(&m.args, 0, &c);
        f.ioctl_as(DRM_IOCTL_AMDGPU_CTX, BASE, &m, KERNEL).map_err(|e| format!("CTX: errno {e}"))?;
        let ctx_id = m.args.u64(0) as u32;
        // Pointers at 256, one header at 1024 that every pointer names: DEPENDENCIES of `each` bytes of zeros.
        for i in 0..n {
            m.args.set(256 + 8 * i, &(BASE + 1024).to_le_bytes());
        }
        let mut h = vec![0u8; drm_amdgpu_cs_chunk::SIZE];
        drm_amdgpu_cs_chunk { chunk_id: AMDGPU_CHUNK_ID_DEPENDENCIES, length_dw: (each / 4) as u32, chunk_data: WIDE }.encode(&mut h).ok_or("encode")?;
        m.args.set(1024, &h);
        let mut a = drm_amdgpu_cs::ZERO;
        a.set_in(&drm_amdgpu_cs_in { ctx_id, bo_list_handle: 0, num_chunks: n as u32, flags: 0, chunks: BASE + 256 });
        put(&m.args, 0, &a);
        let (calls, kills) = (mm_core::oom::OOM_CALLS.get(), mm_core::oom::OOM_KILLS.get());
        let r = f.ioctl_as(DRM_IOCTL_AMDGPU_CS, BASE, &m, KERNEL);
        kassert!(r == Err(ENOMEM), "{n} chunks of {each} bytes with {total} bytes of memory: {r:?}");
        kassert!(mm_core::oom::OOM_CALLS.get() == calls && mm_core::oom::OOM_KILLS.get() == kills, "the OOM killer was asked ({} calls, {} kills)", mm_core::oom::OOM_CALLS.get() - calls, mm_core::oom::OOM_KILLS.get() - kills);
        Ok(())
    })
}
// proves: program-sized GPU lists answer ENOMEM at their kmalloc bound and never wake the OOM killer
ktest!("dr.d1.no_oom_killer", QemuOnly, no_oom_for_program_sized_chunks);

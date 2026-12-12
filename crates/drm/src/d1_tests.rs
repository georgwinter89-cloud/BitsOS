//! RV-7 (audit D1) host tests: the lists a program sizes stop where Linux 7.3.1's allocators stop them (kmalloc's
//! 4 MiB, kvmalloc's INT_MAX) with ENOMEM, before user memory is read where Linux allocates first, and just below
//! the limit the call goes on (EFAULT, EINVAL or done). A "wide" memory serves arrays of any length from one word.

use crate::device;
use crate::dispatch::Caller;
use crate::dr2_tests::MINORS;
use crate::fake::FakeGpu;
use crate::file::MinorKind;
use crate::node::{open_device, OpenDrm};
use crate::uapi::*;
use crate::wire::Wire;
use core::sync::atomic::{AtomicU64, Ordering};
use linux::errno::*;
use std::sync::{Arc, Mutex};
use std::vec;
use std::vec::Vec;
use vfs::fd::FdTable;

const BASE: u64 = 0x10000;
/// Where every 4-byte word reads as `Wide::word`, for 8 GiB.
const WIDE: u64 = 0x1_0000_0000;
const WIDE_LEN: u64 = 8 << 30;
const ME: Caller = Caller { pid: 42, sys_admin: false, sys_nice: false };
/// Linux's KMALLOC_MAX_SIZE.
const K: u64 = 4 << 20;

struct Wide {
    args: Mutex<Vec<u8>>,
    word: AtomicU64,
    /// Bytes read from the wide range.
    read: AtomicU64,
}

impl vfs::sys::UserMem for Wide {
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
        if (WIDE..WIDE + WIDE_LEN).contains(&addr) && addr + buf.len() as u64 <= WIDE + WIDE_LEN {
            let w = (self.word.load(Ordering::SeqCst) as u32).to_le_bytes();
            for (i, b) in buf.iter_mut().enumerate() {
                *b = w[(addr as usize + i) % 4];
            }
            self.read.fetch_add(buf.len() as u64, Ordering::SeqCst);
            return true;
        }
        let a = self.args.lock().unwrap();
        let Some(s) = addr.checked_sub(BASE).map(|s| s as usize) else { return false };
        if s + buf.len() > a.len() {
            return false;
        }
        buf.copy_from_slice(&a[s..s + buf.len()]);
        true
    }
    fn write(&self, addr: u64, data: &[u8]) -> bool {
        if (WIDE..WIDE + WIDE_LEN).contains(&addr) {
            return true;
        }
        let mut a = self.args.lock().unwrap();
        let Some(s) = addr.checked_sub(BASE).map(|s| s as usize) else { return false };
        if s + data.len() > a.len() {
            return false;
        }
        a[s..s + data.len()].copy_from_slice(data);
        true
    }
    fn read_cstr(&self, _addr: u64, _max: usize) -> Result<Vec<u8>, vfs::Errno> {
        Err(EFAULT)
    }
}

struct Fx {
    f: Arc<OpenDrm>,
    fds: Arc<FdTable>,
    m: Wide,
}

impl Fx {
    fn new() -> Fx {
        let d = {
            let _g = MINORS.lock().unwrap_or_else(|e| e.into_inner());
            device::register(Arc::new(FakeGpu::radeon_780m())).unwrap()
        };
        let m = Wide { args: Mutex::new(vec![0; 4096]), word: AtomicU64::new(0), read: AtomicU64::new(0) };
        Fx { f: open_device(d, MinorKind::Render, false).unwrap(), fds: Arc::new(FdTable::new()), m }
    }
    fn put<T: Wire>(&self, v: &T) {
        let mut b = vec![0u8; T::SIZE];
        v.encode(&mut b).unwrap();
        self.m.args.lock().unwrap()[..b.len()].copy_from_slice(&b);
    }
    fn take<T: Wire>(&self) -> T {
        T::decode(&self.m.args.lock().unwrap()[..T::SIZE]).unwrap()
    }
    fn io(&self, cmd: u32) -> Result<i64, vfs::Errno> {
        self.f.ioctl_with(cmd, BASE, &self.m, ME, Some(self.fds.clone()))
    }
    /// `cmd` and whether it read the wide range at all.
    fn io_read(&self, cmd: u32) -> (Result<i64, vfs::Errno>, bool) {
        let r0 = self.m.read.load(Ordering::SeqCst);
        let r = self.io(cmd);
        (r, self.m.read.load(Ordering::SeqCst) != r0)
    }
    fn signaled(&self) -> u32 {
        self.put(&drm_syncobj_create { handle: 0, flags: DRM_SYNCOBJ_CREATE_SIGNALED });
        self.io(DRM_IOCTL_SYNCOBJ_CREATE).unwrap();
        let h = self.take::<drm_syncobj_create>().handle;
        self.m.word.store(h as u64, Ordering::SeqCst);
        h
    }
    fn array(&self, cmd: u32, count: u32) -> (Result<i64, vfs::Errno>, bool) {
        self.put(&drm_syncobj_array { handles: WIDE, count_handles: count, pad: 0 });
        self.io_read(cmd)
    }
    fn wait(&self, count: u32) -> (Result<i64, vfs::Errno>, bool) {
        self.put(&drm_syncobj_wait { handles: WIDE, timeout_nsec: 0, count_handles: count, flags: 0, first_signaled: 0, pad: 0, deadline_nsec: 0 });
        self.io_read(DRM_IOCTL_SYNCOBJ_WAIT)
    }
    fn timeline(&self, cmd: u32, count: u32) -> (Result<i64, vfs::Errno>, bool) {
        self.put(&drm_syncobj_timeline_array { handles: WIDE, points: WIDE, count_handles: count, flags: 0 });
        self.io_read(cmd)
    }
}

/// drm_syncobj_array_find: the handles (count * 4) and then the object pointers (count * 8) within 4 MiB.
#[test]
fn syncobj_handle_lists_stop_at_kmallocs_limit() {
    let fx = Fx::new();
    fx.signaled();
    let most = (K / 8) as u32;
    assert_eq!(fx.array(DRM_IOCTL_SYNCOBJ_SIGNAL, most), (Ok(0), true), "pointer array of exactly 4 MiB");
    assert_eq!(fx.array(DRM_IOCTL_SYNCOBJ_SIGNAL, most + 1), (Err(ENOMEM), true), "handles read, pointer array refused");
    assert_eq!(fx.array(DRM_IOCTL_SYNCOBJ_RESET, most + 1), (Err(ENOMEM), true));
    assert_eq!(fx.array(DRM_IOCTL_SYNCOBJ_SIGNAL, (K / 4) as u32 + 1), (Err(ENOMEM), false), "handle array refused before any read");
    assert_eq!(fx.array(DRM_IOCTL_SYNCOBJ_SIGNAL, u32::MAX), (Err(ENOMEM), false));
    assert_eq!(fx.timeline(DRM_IOCTL_SYNCOBJ_QUERY, most + 1), (Err(ENOMEM), true));
}

/// drm_syncobj_array_wait_timeout: one 64-byte `syncobj_wait_entry` per object within 4 MiB, refused after the
/// handles and points were read and looked up (a missing handle is ENOENT first).
#[test]
fn syncobj_waits_stop_at_64_ki_objects() {
    let fx = Fx::new();
    fx.signaled();
    let most = (K / 64) as u32;
    assert_eq!(fx.wait(most), (Ok(0), true));
    assert_eq!(fx.wait(most + 1), (Err(ENOMEM), true));
    let tw = drm_syncobj_timeline_wait { handles: WIDE, points: WIDE, timeout_nsec: 0, count_handles: most + 1, flags: 0, first_signaled: 0, pad: 0, deadline_nsec: 0 };
    fx.put(&tw);
    assert_eq!(fx.io_read(DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT), (Err(ENOMEM), true));
    fx.m.word.store(0xdead, Ordering::SeqCst);
    assert_eq!(fx.wait(most + 1), (Err(ENOENT), true));
}

/// amdgpu_cs_pass1's chunk pointer array and WAIT_FENCES's fence list: memdup_array_user, kmalloc's 4 MiB, refused
/// before the copy; at the limit the copy runs (here it faults).
#[test]
fn cs_chunks_and_fence_lists_stop_at_kmallocs_limit() {
    let fx = Fx::new();
    let mut c = drm_amdgpu_ctx::ZERO;
    c.set_in(&drm_amdgpu_ctx_in { op: AMDGPU_CTX_OP_ALLOC_CTX, flags: 0, ctx_id: 0, priority: 0 });
    fx.put(&c);
    fx.io(DRM_IOCTL_AMDGPU_CTX).unwrap();
    let ctx_id = u32::from_le_bytes(fx.m.args.lock().unwrap()[0..4].try_into().unwrap());
    let cs = |n: u32, at: u64| {
        let mut a = drm_amdgpu_cs::ZERO;
        a.set_in(&drm_amdgpu_cs_in { ctx_id, bo_list_handle: 0, num_chunks: n, flags: 0, chunks: at });
        fx.put(&a);
        fx.io_read(DRM_IOCTL_AMDGPU_CS)
    };
    let most = (K / 8) as u32;
    // The chunk pointers all read 0: the first chunk header is at an address the program does not have.
    assert_eq!(cs(most, WIDE), (Err(EFAULT), true));
    assert_eq!(cs(most + 1, WIDE), (Err(ENOMEM), false));
    assert_eq!(cs(u32::MAX, WIDE), (Err(ENOMEM), false));

    let wait = |n: u32| {
        let mut a = drm_amdgpu_wait_fences::ZERO;
        a.set_in(&drm_amdgpu_wait_fences_in { fences: WIDE + 0x1000_0000, fence_count: n, wait_all: 1, timeout_ns: 0 });
        fx.put(&a);
        fx.io_read(DRM_IOCTL_AMDGPU_WAIT_FENCES)
    };
    let most = (K / drm_amdgpu_fence::SIZE as u64) as u32;
    // Every fence names context 0, which does not exist (EINVAL, as Linux's amdgpu_ctx_get): the list was read.
    assert_eq!(wait(most), (Err(EINVAL), true));
    assert_eq!(wait(most + 1), (Err(ENOMEM), false));
    assert_eq!(wait(u32::MAX), (Err(ENOMEM), false));
}

/// A CS chunk's data is vmemdup_array_user's (kvmalloc): up to INT_MAX bytes, more is ENOMEM before the copy.
#[test]
fn cs_chunk_data_stops_at_kvmallocs_limit() {
    let fx = Fx::new();
    let mut c = drm_amdgpu_ctx::ZERO;
    c.set_in(&drm_amdgpu_ctx_in { op: AMDGPU_CTX_OP_ALLOC_CTX, flags: 0, ctx_id: 0, priority: 0 });
    fx.put(&c);
    fx.io(DRM_IOCTL_AMDGPU_CTX).unwrap();
    let ctx_id = u32::from_le_bytes(fx.m.args.lock().unwrap()[0..4].try_into().unwrap());
    let chunk = |dw: u32| {
        // The pointer at 1024 names the header at 1040, whose data lies past the program's memory.
        let mut a = fx.m.args.lock().unwrap();
        a[1024..1032].copy_from_slice(&(BASE + 1040).to_le_bytes());
        let mut h = vec![0u8; drm_amdgpu_cs_chunk::SIZE];
        drm_amdgpu_cs_chunk { chunk_id: AMDGPU_CHUNK_ID_DEPENDENCIES, length_dw: dw, chunk_data: BASE + 0x1_0000 }.encode(&mut h).unwrap();
        a[1040..1040 + h.len()].copy_from_slice(&h);
        drop(a);
        let mut cs = drm_amdgpu_cs::ZERO;
        cs.set_in(&drm_amdgpu_cs_in { ctx_id, bo_list_handle: 0, num_chunks: 1, flags: 0, chunks: BASE + 1024 });
        fx.put(&cs);
        fx.io(DRM_IOCTL_AMDGPU_CS)
    };
    assert_eq!(chunk(64), Err(EFAULT));
    assert_eq!(chunk((i32::MAX as u32) / 4 + 1), Err(ENOMEM));
}

/// SYNCOBJ_OUT's post dependencies: `kmalloc_objs` of Linux's 24-byte `amdgpu_cs_post_dep`, so 174762 fit in
/// 4 MiB; one more is ENOMEM before any handle is looked up (the handles here do not exist: EINVAL).
#[test]
fn cs_out_syncobjs_stop_at_kmallocs_limit() {
    let fx = Fx::new();
    let mut c = drm_amdgpu_ctx::ZERO;
    c.set_in(&drm_amdgpu_ctx_in { op: AMDGPU_CTX_OP_ALLOC_CTX, flags: 0, ctx_id: 0, priority: 0 });
    fx.put(&c);
    fx.io(DRM_IOCTL_AMDGPU_CTX).unwrap();
    let ctx_id = u32::from_le_bytes(fx.m.args.lock().unwrap()[0..4].try_into().unwrap());
    fx.m.word.store(0xdead, Ordering::SeqCst);
    let out = |n: u32| {
        // Pointers at 1024 to the headers at 1040 (SYNCOBJ_OUT, its handles in the wide range) and 1056 (an IB,
        // whose data is at 1088): the out chunk comes first in pass 2.
        let mut a = fx.m.args.lock().unwrap();
        a[1024..1032].copy_from_slice(&(BASE + 1040).to_le_bytes());
        a[1032..1040].copy_from_slice(&(BASE + 1056).to_le_bytes());
        let mut h = vec![0u8; drm_amdgpu_cs_chunk::SIZE];
        drm_amdgpu_cs_chunk { chunk_id: AMDGPU_CHUNK_ID_SYNCOBJ_OUT, length_dw: n, chunk_data: WIDE }.encode(&mut h).unwrap();
        a[1040..1040 + h.len()].copy_from_slice(&h);
        drm_amdgpu_cs_chunk { chunk_id: AMDGPU_CHUNK_ID_IB, length_dw: (drm_amdgpu_cs_chunk_ib::SIZE / 4) as u32, chunk_data: BASE + 1088 }.encode(&mut h).unwrap();
        a[1056..1056 + h.len()].copy_from_slice(&h);
        let mut ib = vec![0u8; drm_amdgpu_cs_chunk_ib::SIZE];
        drm_amdgpu_cs_chunk_ib { _pad: 0, flags: 0, va_start: 0x1_0000_0000, ib_bytes: 64, ip_type: AMDGPU_HW_IP_GFX, ip_instance: 0, ring: 0 }.encode(&mut ib).unwrap();
        a[1088..1088 + ib.len()].copy_from_slice(&ib);
        drop(a);
        let mut cs = drm_amdgpu_cs::ZERO;
        cs.set_in(&drm_amdgpu_cs_in { ctx_id, bo_list_handle: 0, num_chunks: 2, flags: 0, chunks: BASE + 1024 });
        fx.put(&cs);
        fx.io(DRM_IOCTL_AMDGPU_CS)
    };
    let most = ((K / 24) as u32, "4 MiB / sizeof(struct amdgpu_cs_post_dep)");
    assert_eq!(out(most.0), Err(EINVAL), "{}: room, then the first handle is missing", most.1);
    assert_eq!(out(most.0 + 1), Err(ENOMEM), "one more: refused before any handle is looked up");
}

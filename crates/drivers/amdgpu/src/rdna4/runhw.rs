//! Wave 45, the join of VM, MM and RT: the card as the runtime reaches it outside every stage, through the kept
//! owner's mappings (`owner`): VRAM through the one write-combined window of BAR0 (`vramio::Vram`), the registers
//! through BAR5 (`RegIo`). A client VM's table stores (`vm12::HwTables`) and the heap's HDP flush go through here
//! (Linux's `amdgpu_vm_cpu_update` through the aperture's `ioremap_wc`, then `amdgpu_device_flush_hdp`,
//! amdgpu_vm_cpu.c:79-133).
//!
//! No stage's guard stands in front of it, so it has its own rule, the narrowest the runtime needs: the HDP flush
//! (its register written with 0, the memory size read behind it, `gart12::flush_hdp`) is the only register it
//! reaches. Once MES runs Linux flushes a VMID's TLB through MES or from the job's ring
//! (`gmc_v12_0_flush_gpu_tlb`, gmc_v12_0.c:315-327; `emit_flush_gpu_tlb`), never by the CPU's engine 17, so none of
//! the hubs' registers is here. A register outside the rule is refused and counted (`refused`). Memory is read
//! only inside VRAM (an MC address below VRAM's base or past its end is refused) and written only inside one live
//! object of the card's heap (`vramheap`: the table slabs, GEM's slabs, the kernel's objects such as scanout B): the
//! ranges the chain keeps or took (the firmware's regions, the secure processor's window, the rings, MES's and the
//! PSP's memory, the firmware's picture) are never an object, so a wrong address of a client VM or a job cannot
//! reach them. The heap's lock is a leaf held only for the look-up, never across the store.

use super::cardcarve::SharedHeap;
use super::gart12::FlushRegs;
use super::vramio::{self, Vram};
use crate::gpucore::psp::Hw;
use hal::mmio::IoMem;

/// A card's registers by byte offset (BAR5 on the card).
pub trait RegIo: Sync {
    fn read32(&self, byte: u32) -> Option<u32>;
    fn write32(&self, byte: u32, value: u32) -> bool;
}

impl RegIo for IoMem {
    fn read32(&self, byte: u32) -> Option<u32> {
        IoMem::read32(self, byte as usize).ok()
    }
    fn write32(&self, byte: u32, value: u32) -> bool {
        IoMem::write32(self, byte as usize, value).is_ok()
    }
}

/// The runtime's `Hw` over one card's kept mappings.
pub struct RunHw<'a> {
    pub vram: &'a dyn Vram,
    pub regs: &'a dyn RegIo,
    /// VRAM's MC base (the `gmc` stage's layout).
    pub mc_base: u64,
    /// The HDP flush's register and the memory size behind it (`FlushRegs::hdp`, `memsize`).
    pub hdp: u32,
    pub memsize: u32,
    /// The objects a write may land in.
    pub heap: &'a SharedHeap,
    /// Registers asked for outside the rule.
    pub refused: u32,
    /// Writes outside every object of the heap.
    pub refused_mem: u32,
}

impl<'a> RunHw<'a> {
    pub fn new(vram: &'a dyn Vram, regs: &'a dyn RegIo, mc_base: u64, f: &FlushRegs, heap: &'a SharedHeap) -> RunHw<'a> {
        RunHw { vram, regs, mc_base, hdp: f.hdp, memsize: f.memsize, heap, refused: 0, refused_mem: 0 }
    }

    /// The VRAM offset of `len` bytes at `mc`, inside the window.
    fn offset(&self, mc: u64, len: usize) -> Option<u64> {
        let off = mc.checked_sub(self.mc_base)?;
        off.checked_add(len as u64).is_some_and(|e| e <= self.vram.len()).then_some(off)
    }

    /// The VRAM offset of a write of `len` bytes at `mc`, inside one object of the heap.
    fn writable(&mut self, mc: u64, len: usize) -> Option<u64> {
        let off = self.offset(mc, len)?;
        let held = len > 0 && self.heap.lock().objects().holding(&(off..off + len as u64)).is_some();
        if !held {
            self.refused_mem += 1;
        }
        held.then_some(off)
    }
}

impl Hw for RunHw<'_> {
    fn reg_read(&mut self, byte: u32) -> Option<u32> {
        if byte != self.memsize && byte != self.hdp {
            self.refused += 1;
            return None;
        }
        self.regs.read32(byte)
    }
    fn reg_write(&mut self, byte: u32, value: u32) -> bool {
        if byte != self.hdp || value != 0 {
            self.refused += 1;
            return false;
        }
        self.regs.write32(byte, value)
    }
    fn mem_read(&mut self, mc: u64, buf: &mut [u8]) -> bool {
        self.offset(mc, buf.len()).is_some_and(|off| vramio::read(self.vram, off, buf))
    }
    fn mem_write(&mut self, mc: u64, data: &[u8]) -> bool {
        self.writable(mc, data.len()).is_some_and(|off| vramio::write(self.vram, off, data))
    }
    /// One 8-byte store: a table entry is never torn (`amdgpu_vm_cpu_update` writes it with `writeq`).
    fn mem_write64(&mut self, mc: u64, value: u64) -> bool {
        self.writable(mc, 8).is_some_and(|off| self.vram.write64(off, value))
    }
    fn store_barrier(&mut self) {
        self.vram.drain();
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    }
    fn now_us(&mut self) -> u64 {
        time::now_ns() / 1000
    }
    fn delay_us(&mut self, us: u64) {
        time::delay_us(us);
    }
}

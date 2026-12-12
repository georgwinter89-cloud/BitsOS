//! Radeon 780M as one whole-GPU device object (owner: GX). GX-D1: `gpu::Gpu` owns the PCI function, its BARs and
//! the MMIO owner (`dcn::DcnRegs`); GX-D2: IP blocks by version (`ip`); the display engine is the `dcn` part:
//! the read-only attach (`attach`, V1 gates 1-8), the KMS view (`kms`, GX-D5), the snapshot and its MCP tools
//! (`snapshot`, `tools`); GX-D3: buffer objects over the carve-out (`bo`); GX-3: page flips (`flip` register
//! sequences, `scanout` state, `live` kernel glue and gopfb's fbdev engine). Design: V2-PLAN.md §8a.7
//! (GX-D1..D9), plan/spec/gpu.md §11. GX-6/GX-6m (render side): the common core (`gpucore`: discovery, firmware names), one
//! module per IP block and version chosen from the discovery table (`ipmod`), the read-only probe (`probe`,
//! `tools_gx`). GX-7a: the PSP bring-up against a fake (`gpucore::psp`, `ucode`, `fwload`, `pspfake`,
//! `ipmod::psp13`). GX-7b: the bring-up register owner and the start-state classifier (`gpucore::bringup`,
//! `gpucore::classify`), their live glue (`state`) and the carve-out as the CPU reads it (`carve`).
//! GX-7c: the fakes grown to the real chip, the scanout watcher and the Linux-diff harness (`gpucore::{smufake,
//! gcfake, fakechip, watch, regtrace, regdiff}`, `ktests_fakes`). GX-7d: the real PSP path, M1/M2 (`gpucore::
//! pspbringup` the run, `psplive` the live device, bus master and Quiesce, MCP `gx_bringup`; `ktests_bringup`).
//! GX-7h: the GART and VMID 0 on both hubs (`gpucore::{gmc, carvetable, hubfake}`, `gx_bringup {"until":"gart"}`;
//! `ktests_gmc`). GX-8a: the memory half of the hardware backend behind `drm::GpuDevice` (`hw`, `gx_bringup
//! {"until":"backend"}`; `ktests_hw`). GX-8b: its job half (`hw::jobs`, `ktests_hw_jobs`). GX-8c: the same at every boot
//! (`hw::boot`, `ktests_hw_boot`).
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod attach;
pub mod bo;
pub mod carve;
pub mod consoleslot;
pub mod cursor;
pub mod dcn;
pub mod devs;
pub mod edid_modes;
pub mod flip;
pub mod flip_test;
pub mod gfxoff;
pub mod gpu;
pub mod dpm;
mod dpm_asleep;
pub mod dpm_live;
pub mod dpm_table;
pub mod gpucore;
pub mod hw;
pub mod ip;
pub mod ipmod;
pub mod kms;
pub mod layout;
pub mod live;
pub mod mode;
pub mod modeset;
pub mod probe;
pub mod psplive;
pub mod rdna4;
pub mod switch;
pub mod refusal;
pub mod scanflip;
pub mod scanout;
pub mod snapshot;
pub mod state;
pub mod tools;
pub mod tools_cursor;
pub mod tools_gpu;
pub mod tools_gx;
pub mod tools_round;

mod ktests;
mod ktests_bringup;
pub(crate) mod ktests_devs;
pub(crate) mod ktests_dpm;
pub(crate) mod ktests_dpm_edges;
mod ktests_fakes;
mod ktests_gmc;
mod ktests_gx;
mod ktests_hw;
mod ktests_hw_chain;
mod ktests_hw_boot;
mod ktests_hw_ih;
mod ktests_hw_jobs;
mod ktests_hw_ladder;
mod ktests_hw_lost;
mod ktests_hw_queue;
mod ktests_hw_reset;
mod ktests_psp;
mod ktests_rdna4;
mod ktests_rdna4cp;
mod ktests_rdna4dal;
mod ktests_rdna4dcn;
mod ktests_rdna4dmub;
mod ktests_rdna4flip;
mod ktests_rdna4idle;
mod ktests_rdna4gc;
pub(crate) mod ktests_rdna4heap;
pub(crate) mod ktests_rdna4heapedge;
pub(crate) mod ktests_rdna4gd;
pub(crate) mod ktests_rdna4gdvm;
pub(crate) mod ktests_rdna4gdnode;
pub(crate) mod ktests_rdna4gdneg;
pub(crate) mod ktests_rdna4join;
pub(crate) mod ktests_rdna4joinedge;
mod ktests_rdna4mess;
pub(crate) mod ktests_rdna4ms;
mod ktests_rdna4nb;
mod ktests_rdna4owner;
mod ktests_rdna4boot;
pub(crate) mod ktests_rdna4bootrig;
mod ktests_rdna4join47;
pub(crate) mod ktests_rdna4round;
pub(crate) mod ktests_rdna4pmfw;
mod ktests_rdna4mes;
pub(crate) mod ktests_rdna4ring;
mod ktests_rdna4job;
pub(crate) mod ktests_rdna4jobbound;
pub(crate) mod ktests_rdna4jobedge;
pub(crate) mod ktests_rdna4jobhalf;
pub(crate) mod ktests_rdna4jobrig;
pub(crate) mod ktests_rdna4sdma;
pub(crate) mod ktests_rdna4w46;
pub(crate) mod ktests_rdna4w46card;
pub(crate) mod ktests_rdna4w46fix;
pub(crate) mod ktests_rdna4w46scan;
mod ktests_rdna4thermal;
mod ktests_rdna4vm;
pub(crate) mod ktests_rdna4w43;
mod ktests_gfxring;
mod ktests_mes;
mod ktests_sdma;
mod ktests_reinit;
mod ktests_vm;
pub(crate) mod ktests_vcn;
pub(crate) mod ktests_vcn_jobs;

#[cfg(test)]
mod tests;

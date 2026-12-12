//! What the playback (`pcm`) and the capture (`cpcm`) substream answer alike in `snd_pcm_common_ioctl`
//! (pcm_native.c:3288): the argument copies, the arms whose work does not depend on the direction, and the
//! software parameters' checks. The arms that differ stay in each file.

use super::abi::*;
use super::params::{Constraints, HwParams};
use uapi::errno::*;
use core::ops::DerefMut;
use vfs::sys::UserMem;
use vfs::Errno;

/// The software parameters (`snd_pcm_sw_params`) a stream keeps.
pub(super) struct Sw {
    pub tstamp_mode: i32,
    pub avail_min: u64,
    pub start_threshold: u64,
    pub stop_threshold: u64,
    pub silence_threshold: u64,
    pub silence_size: u64,
}

impl Sw {
    /// Before the first PCM_SW_PARAMS.
    pub(super) const OPEN: Sw =
        Sw { tstamp_mode: 0, avail_min: 1, start_threshold: 1, stop_threshold: 0, silence_threshold: 0, silence_size: 0 };

    /// `snd_pcm_sw_params`'s checks (pcm_native.c:913) of the program's struct `b` against the setup's `buffer` and
    /// `boundary`: the new parameters and, from protocol 2.0.12 on, the timestamp type the program asks for.
    pub(super) fn parse(b: &[u8], buffer: u64, boundary: u64) -> Result<(Sw, Option<u32>), Errno> {
        let mode = get_i32(b, sw::TSTAMP_MODE);
        let proto = get_u32(b, sw::PROTO);
        let ttype = get_u32(b, sw::TSTAMP_TYPE);
        let avail_min = get_u64(b, sw::AVAIL_MIN);
        let (sil_thr, sil_size) = (get_u64(b, sw::SILENCE_THRESHOLD), get_u64(b, sw::SILENCE_SIZE));
        if !(0..=TSTAMP_ENABLE).contains(&mode) {
            return Err(EINVAL);
        }
        let new_proto = proto >= (2 << 16) | 12;
        if new_proto && ttype > TSTAMP_TYPE_LAST {
            return Err(EINVAL);
        }
        if avail_min == 0 {
            return Err(EINVAL);
        }
        if sil_size >= boundary {
            if sil_thr != 0 {
                return Err(EINVAL);
            }
        } else if sil_size > sil_thr || sil_thr > buffer {
            return Err(EINVAL);
        }
        let sw = Sw {
            tstamp_mode: mode,
            avail_min,
            start_threshold: get_u64(b, sw::START_THRESHOLD),
            stop_threshold: get_u64(b, sw::STOP_THRESHOLD),
            silence_threshold: sil_thr,
            silence_size: sil_size,
        };
        Ok((sw, new_proto.then_some(ttype)))
    }
}

/// What the shared arms ask of a stream's state; `pcm::St` and `cpcm::St` answer it each for its direction.
pub(super) trait Stream {
    /// The setup HW_FREE takes away.
    type Run;
    /// `runtime->state`.
    fn state(&self) -> u32;
    /// `do_pcm_hwsync` (pcm_native.c:2910).
    fn hwsync(&mut self) -> Result<(), Errno>;
    /// `snd_pcm_calc_delay`.
    fn delay(&mut self) -> i64;
    /// Transfers in progress, or HW_PARAMS replacing the setup.
    fn in_use(&self) -> bool;
    /// The setup's channel count (0 without a setup).
    fn channels(&self) -> u32;
    /// HW_FREE's change: the setup goes, the stream is OPEN again.
    fn free(&mut self) -> Option<Self::Run>;
    /// The setup's buffer and boundary.
    fn setup(&self) -> Option<(u64, u64)>;
    /// SW_PARAMS' change: the new parameters, and the timestamp type when the program gave one.
    fn keep_sw(&mut self, sw: Sw, ttype: Option<u32>);
}

/// `Stream` for a direction's `St`, `Run` and `Phase` (the names at the call): both keep these fields alike.
macro_rules! impl_stream {
    () => {
        impl super::common::Stream for St {
            type Run = Run;
            fn state(&self) -> u32 {
                St::state(self)
            }
            fn hwsync(&mut self) -> Result<(), Errno> {
                St::hwsync(self)
            }
            fn delay(&mut self) -> i64 {
                St::delay(self)
            }
            fn in_use(&self) -> bool {
                self.busy > 0 || self.reconf
            }
            fn channels(&self) -> u32 {
                self.run.as_ref().map_or(0, |r| r.channels)
            }
            fn free(&mut self) -> Option<Run> {
                self.phase = Phase::Open;
                self.run.take()
            }
            fn setup(&self) -> Option<(u64, u64)> {
                self.run.as_ref().map(|r| (r.buffer, r.boundary))
            }
            fn keep_sw(&mut self, sw: super::common::Sw, ttype: Option<u32>) {
                self.sw = sw;
                if let Some(t) = ttype {
                    self.tstamp_type = t;
                }
            }
        }
    };
}
pub(super) use impl_stream;

/// `snd_pcm_hw_free` (pcm_native.c) on the locked state `st`; the old setup is dropped after the unlock.
pub(super) fn hw_free<S: Stream>(mut st: impl DerefMut<Target = S>) -> Result<(), Errno> {
    if st.in_use() {
        return Err(EBUSY);
    }
    if !matches!(st.state(), STATE_SETUP | STATE_PREPARED) {
        return Err(EBADFD);
    }
    let old = st.free();
    drop(st);
    drop(old);
    Ok(())
}

/// `snd_pcm_sw_params` (pcm_native.c:913) as both directions do it: the checks against the setup, the new parameters
/// kept, the boundary filled into `b` and returned.
pub(super) fn set_sw<S: Stream>(st: &mut S, b: &mut [u8]) -> Result<u64, Errno> {
    if st.state() == STATE_OPEN {
        return Err(EBADFD);
    }
    let Some((buffer, boundary)) = st.setup() else { return Err(EBADFD) };
    let (sw, ttype) = Sw::parse(b, buffer, boundary)?;
    st.keep_sw(sw, ttype);
    put_u64(b, sw::BOUNDARY, boundary);
    Ok(boundary)
}

/// PCM_CHANNEL_INFO's count: EBADFD before a setup.
pub(super) fn setup_channels<S: Stream>(st: &S) -> Result<u32, Errno> {
    if st.state() == STATE_OPEN {
        return Err(EBADFD);
    }
    Ok(st.channels())
}

/// PCM_DELAY; `lock` gives the stream's state, which is unlocked before the copy out.
pub(super) fn delay<S: Stream, G: DerefMut<Target = S>>(mem: &dyn UserMem, arg: u64, lock: impl FnOnce() -> G) -> Result<i64, Errno> {
    let d = {
        let mut st = lock();
        st.hwsync()?;
        st.delay()
    };
    put(mem, arg, &d.to_le_bytes())
}

/// PCM_SYNC_PTR: `sync` reads and fills the program's struct.
pub(super) fn sync_ptr(mem: &dyn UserMem, arg: u64, sync: impl FnOnce(&mut [u8]) -> Result<(), Errno>) -> Result<i64, Errno> {
    let mut b = read_arg::<SYNC_PTR_SIZE>(mem, arg)?;
    sync(&mut b)?;
    put(mem, arg, &b)
}

pub(super) fn read_arg<const N: usize>(mem: &dyn UserMem, arg: u64) -> Result<[u8; N], Errno> {
    let mut b = [0u8; N];
    if mem.read(arg, &mut b) { Ok(b) } else { Err(EFAULT) }
}

pub(super) fn put(mem: &dyn UserMem, arg: u64, b: &[u8]) -> Result<i64, Errno> {
    if mem.write(arg, b) { Ok(0) } else { Err(EFAULT) }
}

/// PCM_TTSTAMP's value.
pub(super) fn tstamp_type(mem: &dyn UserMem, arg: u64) -> Result<u32, Errno> {
    let v = i32::from_le_bytes(read_arg::<4>(mem, arg)?);
    if v < 0 || v as u32 > TSTAMP_TYPE_LAST {
        return Err(EINVAL);
    }
    Ok(v as u32)
}

/// PCM_HW_REFINE (the constraints) or PCM_HW_PARAMS (`set`, the stream's setup).
pub(super) fn hw_refine_or_params(
    cons: &Constraints,
    cmd: u64,
    mem: &dyn UserMem,
    arg: u64,
    set: impl FnOnce(&mut HwParams) -> Result<(), Errno>,
) -> Result<i64, Errno> {
    let raw = read_arg::<HW_PARAMS_SIZE>(mem, arg)?;
    let mut p = HwParams::decode(&raw);
    if cmd == PCM_HW_REFINE {
        cons.refine(&mut p)?;
        cons.fixup(&mut p)?;
    } else {
        set(&mut p)?;
    }
    put(mem, arg, &p.encode())
}

/// PCM_SW_PARAMS: the struct goes back to the program whatever `set` answered.
pub(super) fn sw_params(mem: &dyn UserMem, arg: u64, set: impl FnOnce(&mut [u8]) -> Result<(), Errno>) -> Result<i64, Errno> {
    let mut b = read_arg::<SW_PARAMS_SIZE>(mem, arg)?;
    let r = set(&mut b);
    put(mem, arg, &b)?;
    r.map(|_| 0)
}

/// PCM_STATUS and PCM_STATUS_EXT (`fill`: the stream's status into the zeroed struct; EXT keeps the program's
/// audio_tstamp_data).
pub(super) fn status(cmd: u64, mem: &dyn UserMem, arg: u64, fill: impl FnOnce(&mut [u8], bool)) -> Result<i64, Errno> {
    let mut b = [0u8; STATUS_SIZE];
    let at = status::AUDIO_TSTAMP_DATA;
    if cmd == PCM_STATUS_EXT && !mem.read(arg.wrapping_add(at as u64), &mut b[at..at + 4]) {
        return Err(EFAULT);
    }
    fill(&mut b, cmd == PCM_STATUS_EXT);
    put(mem, arg, &b)
}

/// PCM_CHANNEL_INFO; `channels`: the setup's count (EBADFD before a setup).
pub(super) fn channel_info(mem: &dyn UserMem, arg: u64, channels: impl FnOnce() -> Result<u32, Errno>) -> Result<i64, Errno> {
    let mut b = read_arg::<CHANNEL_INFO_SIZE>(mem, arg)?;
    let ch = get_u32(&b, 0);
    if ch >= channels()? {
        return Err(EINVAL);
    }
    // No MMAP in the setup's info: offset -1 (pcm_lib.c:1732).
    b.fill(0);
    put_u32(&mut b, 0, ch);
    put_u64(&mut b, 8, u64::MAX);
    put(mem, arg, &b)
}

/// PCM_WRITEN_FRAMES and PCM_READN_FRAMES: RW_INTERLEAVED only, so the non-interleaved transfer is refused
/// (pcm_lib.c:2230) once the stream has a setup.
pub(super) fn xfern(mem: &dyn UserMem, arg: u64, opened_only: bool) -> Result<i64, Errno> {
    if opened_only {
        return Err(EBADFD);
    }
    if !mem.write(arg, &[0; 8]) {
        return Err(EFAULT);
    }
    Err(EINVAL)
}

/// PCM_REWIND and PCM_FORWARD: the frames are read and the word zeroed, `moved` moves a non-zero count, and what it
/// moved (or -errno) is written back.
pub(super) fn rewind_forward(mem: &dyn UserMem, arg: u64, moved: impl FnOnce(u64) -> Result<u64, Errno>) -> Result<i64, Errno> {
    let mut b = [0u8; 8];
    if !mem.read(arg, &mut b) || !mem.write(arg, &[0; 8]) {
        return Err(EFAULT);
    }
    let frames = u64::from_le_bytes(b);
    let r = if frames == 0 { Ok(0) } else { moved(frames) };
    let v = match r {
        Ok(n) => n as i64,
        Err(e) => -e,
    };
    if !mem.write(arg, &v.to_le_bytes()) {
        return Err(EFAULT);
    }
    r.map(|_| 0)
}

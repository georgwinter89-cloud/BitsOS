//! What the memfd test binaries share: a program's memory as one growing buffer of strings.

use std::cell::RefCell;
use uapi::errno::*;
use vfs::Errno;
use vfs::sys::UserMem;

pub const BASE: u64 = 0x1000_0000;

pub struct Mem(pub RefCell<Vec<u8>>);

impl Mem {
    pub fn put(&self, s: &[u8]) -> u64 {
        let mut b = self.0.borrow_mut();
        let at = b.len() as u64;
        b.extend_from_slice(s);
        b.push(0);
        BASE + at
    }
}

impl UserMem for Mem {
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
        let b = self.0.borrow();
        let Some(off) = addr.checked_sub(BASE).map(|o| o as usize) else { return false };
        match b.get(off..off + buf.len()) {
            Some(src) => {
                buf.copy_from_slice(src);
                true
            }
            None => false,
        }
    }
    fn write(&self, _addr: u64, _data: &[u8]) -> bool {
        false
    }
    fn read_cstr(&self, addr: u64, max: usize) -> Result<Vec<u8>, Errno> {
        let b = self.0.borrow();
        let off = addr.checked_sub(BASE).ok_or(EFAULT)? as usize;
        let avail = b.get(off..).ok_or(EFAULT)?;
        match avail.iter().take(max).position(|&c| c == 0) {
            Some(n) => Ok(avail[..n].to_vec()),
            None if avail.len() >= max => Err(ENAMETOOLONG),
            None => Err(EFAULT),
        }
    }
}

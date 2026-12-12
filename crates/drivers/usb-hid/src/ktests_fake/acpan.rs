//! A fake office mouse with a horizontal wheel (Consumer page AC Pan, 0x0C/0x0238; QEMU's devices have none):
//! one notch right and one left, read as an evdev client reads `/dev/input/eventN`, give REL_HWHEEL +1 and -1,
//! each with its REL_HWHEEL_HI_RES +120 and -120 (AC Pan maps to the high-resolution pair as the vertical wheel
//! does, hidparse `Special::HiRes`). A report without a pan moves nothing.

use super::{Fake, with_device};
use alloc::format;
use alloc::vec::Vec;
use console::evdev;
use console::evdevfs::{self, EVENT_SIZE, Handle};
use hidparse::codes::*;
use ktest::{TestResult, kassert, ktest};

/// Report ID 2: 5 buttons, X/Y 12 bits each, wheel, AC Pan (hidparse tests/devices.rs
/// `five_button_mouse_with_wheel_and_ac_pan`).
const PAN_MOUSE: &[u8] = &[0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x02, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09, 0x19, 0x01,
    0x29, 0x05, 0x15, 0x00, 0x25, 0x01, 0x95, 0x05, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x03, 0x81, 0x01, 0x05, 0x01,
    0x16, 0x01, 0xf8, 0x26, 0xff, 0x07, 0x75, 0x0c, 0x95, 0x02, 0x09, 0x30, 0x09, 0x31, 0x81, 0x06, 0x15, 0x81, 0x25, 0x7f,
    0x75, 0x08, 0x95, 0x01, 0x09, 0x38, 0x81, 0x06, 0x05, 0x0c, 0x0a, 0x38, 0x02, 0x95, 0x01, 0x81, 0x06, 0xc0, 0xc0];

/// The (type, code, value) of what the client has queued, without SYN and MSC.
fn queued(h: &Handle) -> Result<Vec<(u16, u16, i32)>, alloc::string::String> {
    if !h.events().contains(vfs::Events::IN) {
        return Ok(Vec::new());
    }
    let mut b = [0u8; EVENT_SIZE * 32];
    let n = h.read(&mut b, true, &|| false).map_err(|e| format!("read: errno {e}"))?;
    Ok(b[..n]
        .chunks(EVENT_SIZE)
        .map(|e| (u16::from_le_bytes([e[16], e[17]]), u16::from_le_bytes([e[18], e[19]]), i32::from_le_bytes([e[20], e[21], e[22], e[23]])))
        .filter(|&(t, _, _)| t != EV_SYN && t != EV_MSC)
        .collect())
}

fn ac_pan() -> TestResult {
    let _console = console::ktest_lease::ConsoleLease::take()?;
    let mouse = Fake::new("acpan", 0x00A9, 0, 0, PAN_MOUSE, 0);
    with_device(&mouse, 221, |_, h| {
        let h = h.ok_or("the pan mouse is not bound")?;
        let n = h.numbers();
        kassert!(n.len() == 1, "input devices {n:?}");
        let dev = evdev::devices().into_iter().find(|d| d.number == n[0]).ok_or("input device not registered")?;
        kassert!(dev.info.caps.rel.contains(&REL_HWHEEL) && dev.info.caps.rel.contains(&REL_HWHEEL_HI_RES), "rel caps {:?}", dev.info.caps.rel);
        evdevfs::sync();
        let path = format!("/dev/input/event{}", dev.number);
        kassert!(vfs::root_ns().lookup(&path).is_ok(), "{path} not made");
        let client = Handle::open(&dev).map_err(|e| format!("open {path}: errno {e}"))?;
        queued(&client)?;
        mouse.feed(&[2, 0, 0, 0, 0, 0, 0x01]);
        let right = queued(&client)?;
        kassert!(right == [(EV_REL, REL_HWHEEL, 1), (EV_REL, REL_HWHEEL_HI_RES, 120)], "one notch right: {right:?}");
        mouse.feed(&[2, 0, 0, 0, 0, 0, 0xFF]);
        let left = queued(&client)?;
        kassert!(left == [(EV_REL, REL_HWHEEL, -1), (EV_REL, REL_HWHEEL_HI_RES, -120)], "one notch left: {left:?}");
        mouse.feed(&[2, 0, 0, 0, 0, 0, 0]);
        let still = queued(&client)?;
        kassert!(still.is_empty(), "a report without a pan: {still:?}");
        Ok(())
    })
}
ktest!("in.hid.fake_acpan", QemuOnly, ac_pan);

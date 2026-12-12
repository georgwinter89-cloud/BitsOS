//! Wave 47 (BW): who installs gopfb's one flip engine (`gopfb::fbdev::flip::install`). Linux's rule for who drives
//! the console: the driver of the GPU whose BAR holds the firmware's framebuffer (`video_is_primary_device`,
//! arch/x86/video/video-common.c:32-65; the console's aperture goes to it, `aperture_remove_conflicting_pci_devices`,
//! amdgpu_device.c:3969). BitsOS knows that GPU as `devs::Device::display` (its BAR0 holds the GOP picture,
//! `devs::order`): the 780M's display probe installs its engine on the Mini-PC as it did from its initcall, the
//! card's start on the Gaming-PC, and a GPU that is not the console's never touches the slot. A machine where no GPU
//! is the console's (QEMU) keeps the slot empty: fbdev copies into the GOP framebuffer, as it did with an engine
//! that never attached.

use crate::devs::Device;
use alloc::format;
use alloc::string::String;

/// `install` for `dev` only if it shows the console's picture (`Device::display`, the rule above); the refusal in
/// plain words either way.
pub fn take(dev: &Device, install: fn() -> Result<(), &'static str>) -> Result<(), String> {
    if !dev.display {
        return Err(format!("{} does not show the firmware's picture: gopfb's flip engine is not its", dev.card_name()));
    }
    install().map_err(String::from)?;
    klog::event!(Info, "dcn", "flip.installed", card = dev.index, family = format!("{:?}", dev.family).as_str(); "gopfb's flip engine is this GPU's: it shows the console");
    Ok(())
}

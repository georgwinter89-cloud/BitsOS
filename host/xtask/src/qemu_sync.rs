//! The images a QEMU run writes are on the host's disk before QEMU starts (`fdatasync`). A scenario that builds a
//! stick image (mkfs plus two generations, about 160 MB) and boots it at once otherwise leaves that backlog in the
//! host's page cache, and the guest's first durable write (SYNCHRONIZE CACHE, QEMU's own fdatasync of the image)
//! waits until the host wrote all of it out: bt/65-gp-tiers' MCP `write_file` passed its 10 s deadline on a busy
//! /daten (an fdatasync of a fresh 450 MB file took 19.8 s there, desk 27.11.). The wait belongs before the run's
//! clock starts, not inside the guest's deadlines.
use crate::refuse;
use std::path::Path;
use std::time::Instant;

/// Syncs every regular file among the writable `-drive` images of `args`; a `fat:` folder or a file that is not
/// there (QEMU reports that one itself) is left out. A file that cannot be opened or synced is the run's error.
pub fn sync_images(args: &[String]) -> Result<usize, String> {
    let started = Instant::now();
    let files = images_to_sync(args);
    for f in &files {
        std::fs::File::open(f)
            .and_then(|h| h.sync_data())
            .map_err(|e| format!("cannot sync the QEMU image {f} to the host's disk before the start: {e}\nxtask: QEMU was not started."))?;
    }
    let took = started.elapsed();
    if took.as_secs() >= 1 {
        eprintln!("xtask: {} image(s) synced to the host's disk in {:.1} s before QEMU's start", files.len(), took.as_secs_f64());
    }
    Ok(files.len())
}

fn images_to_sync(args: &[String]) -> Vec<String> {
    refuse::writable_drive_files(args).into_iter().filter(|f| !f.starts_with("fat:") && Path::new(f).is_file()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|x| x.to_string()).collect()
    }

    /// The stick and every extra raw image are synced before QEMU starts, read-only firmware and the rest left out.
    #[test]
    fn the_stick_and_the_extra_raw_images_are_synced_the_rest_left_out() {
        let d = std::env::temp_dir().join(format!("xt-qemu-sync-{}", std::process::id()));
        std::fs::create_dir_all(d.join("esp")).unwrap();
        let file = |n: &str| {
            let p = d.join(n);
            std::fs::write(&p, b"image").unwrap();
            p.display().to_string()
        };
        let (stick, nvme, usb, vars, code) = (file("stick.img"), file("nvme.img"), file("usb,,x.img"), file("vars.fd"), file("code.fd"));
        let missing = d.join("gone.img").display().to_string();
        let a = args(&[
            "-drive", &format!("if=pflash,format=raw,readonly=on,file={code}"),
            "-drive", &format!("if=pflash,format=raw,file={vars}"),
            "-drive", &format!("if=none,id=stick,format=raw,file={stick}"),
            "-device", "usb-storage,bus=xhci.0,drive=stick",
            "-drive", &format!("if=none,id=gpnv,format=raw,file={nvme}"),
            "-drive", &format!("if=none,id=u2,format=raw,file={}", usb.replace(',', ",,")),
            "-drive", &format!("if=none,id=esp,format=raw,file=fat:rw:{}", d.join("esp").display()),
            "-drive", &format!("if=none,id=g,format=raw,file={missing}"),
            "-serial", &format!("file:{}", d.join("serial.log").display()),
        ]);
        assert_eq!(images_to_sync(&a), vec![vars, stick, nvme, usb], "readonly firmware, fat: folders and missing files are left out");
        assert_eq!(sync_images(&a), Ok(4));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// An image that cannot be opened for the sync is the run's error.
    #[test]
    fn an_image_that_cannot_be_opened_is_the_runs_error() {
        let d = std::env::temp_dir().join(format!("xt-qemu-sync-err-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let img = d.join("locked.img");
        std::fs::write(&img, b"image").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&img, std::fs::Permissions::from_mode(0o000)).unwrap();
        let a = args(&["-drive", &format!("if=none,id=stick,format=raw,file={}", img.display())]);
        let r = sync_images(&a);
        std::fs::set_permissions(&img, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        let e = r.expect_err("an unreadable image stops the start");
        assert!(e.contains("locked.img") && e.contains("QEMU was not started"), "{e}");
    }
}

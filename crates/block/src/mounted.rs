//! What a mounted file system says about itself, found by the block device it was mounted from (`msd1p1`, the name
//! its mount's source shows as `/dev/msd1p1`): the label and the id blkid would report. The file system keeps the
//! facts and publishes a weak reference at its mount, withdrawing it at its unmount; `/sys/class/block/<dev>/` shows
//! them (syscall's procfs), so every program reads them in one place (Georg 28.11.2026).

use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use ksync::SpinLock;

/// A mounted file system's own name and id.
pub trait Facts: Send + Sync {
    /// The label as blkid reports it (`LABEL=`); None when it has none.
    fn label(&self) -> Option<String>;
    /// The id as blkid reports it (`UUID=`): `1A2B-3C4D` for a FAT volume serial; None when it reports none.
    fn id(&self) -> Option<String>;
}

static LIST: SpinLock<Vec<(String, Weak<dyn Facts>)>> = SpinLock::named("block.mounted", Vec::new());

/// The file system mounted from device `dev` publishes its facts (a later one for the same device replaces it).
pub fn publish(dev: &str, f: Weak<dyn Facts>) {
    let mut l = LIST.lock();
    l.retain(|(n, w)| n != dev && w.strong_count() > 0);
    l.push((String::from(dev), f));
}

/// The file system `f` was unmounted (only that one: a newer mount of its device keeps its entry).
pub fn withdraw(f: &Weak<dyn Facts>) {
    LIST.lock().retain(|(_, w)| !Weak::ptr_eq(w, f) && w.strong_count() > 0);
}

/// The facts of the file system mounted from device `dev`, if one is.
pub fn of(dev: &str) -> Option<Arc<dyn Facts>> {
    LIST.lock().iter().find(|(n, _)| n == dev).and_then(|(_, w)| w.upgrade())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Vol(&'static str);
    impl Facts for Vol {
        fn label(&self) -> Option<String> {
            Some(self.0.into())
        }
        fn id(&self) -> Option<String> {
            Some("1A2B-3C4D".into())
        }
    }

    fn weak(a: &Arc<Vol>) -> Weak<dyn Facts> {
        Arc::downgrade(a) as Weak<dyn Facts>
    }

    /// A block device shows the facts of the file system mounted from it until that is withdrawn.
    #[test]
    fn a_device_shows_its_mounted_file_system_until_it_is_withdrawn() {
        let (a, b) = (Arc::new(Vol("A")), Arc::new(Vol("B")));
        publish("t1p1", weak(&a));
        assert_eq!(of("t1p1").and_then(|f| f.label()).as_deref(), Some("A"));
        assert!(of("t1p2").is_none(), "another device has nothing");
        // A newer mount of the device replaces it; withdrawing the old one then leaves the new one.
        publish("t1p1", weak(&b));
        withdraw(&weak(&a));
        assert_eq!(of("t1p1").and_then(|f| f.label()).as_deref(), Some("B"));
        withdraw(&weak(&b));
        assert!(of("t1p1").is_none());
        // A file system that ended without withdrawing shows nothing either.
        let c = Arc::new(Vol("C"));
        publish("t1p3", weak(&c));
        drop(c);
        assert!(of("t1p3").is_none());
    }
}

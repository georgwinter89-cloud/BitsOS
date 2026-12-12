//! `volume.first_change`: what vs/30-snapshots' next red will name (W62 KR), checked in the log itself.

use super::*;

/// The `volume.first_change` records of volume `v` since `seq` that name exactly `fields` (tests run in parallel and
/// volume ids repeat across pools: each case uses offsets no other test writes first after a snapshot).
fn first_changes(seq: u64, v: u64, fields: &str) -> usize {
    let want = alloc::format!("id={v} {fields} ");
    klog::read_since(seq, 100_000).iter().filter(|r| r.name == "volume.first_change" && r.text.starts_with(&want)).count()
}

/// The first change after each snapshot is logged once with its byte place, length and kind; a refused write is none.
#[test]
fn the_first_change_is_logged_with_its_place_and_kind() {
    let d = dev(512, 64, 4096, 8);
    let mut p = Pool::format(d.clone(), cfg(4096)).unwrap();
    let v = p.create_volume("a", 16 * 4096, 1).unwrap();
    p.write(v, 16, &block(1, 4096), false, Normal).unwrap();
    let seq = klog::next_seq();
    p.snapshot(v, "one", 2, true).unwrap();
    p.commit().unwrap();
    // Two blocks at block 11: chunk 1, 1536 bytes into it.
    p.write(v, 11, &block(2, 1024), false, Normal).unwrap();
    p.write(v, 13, &block(3, 512), false, Normal).unwrap();
    assert_eq!(first_changes(seq, v, "at=5632 len=1024 what=write"), 1, "{:?}", klog::read_since(seq, 100));
    assert_eq!(first_changes(seq, v, "at=6656 len=512 what=write"), 0, "only the first change after a snapshot");

    // A write the device refuses changes nothing: not logged, the next one is.
    p.snapshot(v, "two", 3, true).unwrap();
    d.fail_write_after(Some(0));
    assert!(p.write(v, 27, &block(4, 512), false, Normal).is_err());
    d.fail_write_after(None);
    assert_eq!(first_changes(seq, v, "at=13824 len=512 what=write"), 0, "a failed write is no change");
    p.write(v, 27, &block(4, 512), false, Normal).unwrap();
    assert_eq!(first_changes(seq, v, "at=13824 len=512 what=write"), 1);

    // A discard names the whole chunk it unmaps (chunk 2, written before the snapshot).
    p.snapshot(v, "three", 4, true).unwrap();
    p.discard(v, 16, 8).unwrap();
    assert_eq!(first_changes(seq, v, "at=8192 len=4096 what=discard"), 1);
}

/// A snapshot arms the note, a commit alone keeps it, and the first write or discard after it spends it.
#[test]
fn the_first_change_after_a_snapshot_is_noted_once() {
    let d = dev(512, 64, 4096, 8);
    let mut p = Pool::format(d, cfg(4096)).unwrap();
    let v = p.create_volume("a", 16 * 4096, 1).unwrap();
    let noted = |p: &Pool| p.vols[&v].unchanged_since_snap;
    p.write(v, 0, &block(1, 512), false, Normal).unwrap();
    assert!(!noted(&p), "no snapshot yet: nothing to note");
    p.snapshot(v, "one", 2, true).unwrap();
    assert!(noted(&p), "armed by the snapshot");
    p.commit().unwrap();
    assert!(noted(&p), "a commit alone is no change");
    p.write(v, 0, &block(2, 512), false, Normal).unwrap();
    assert!(!noted(&p), "the first write after it");
    p.snapshot(v, "two", 3, true).unwrap();
    p.discard(v, 0, 8).unwrap();
    assert!(!noted(&p), "the first discard after it");
}

//! Host tests of the image cache's mechanics; image_tests.rs builds real initramfs through it.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn root(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("xt-cache-{name}-{}", std::process::id()));
    unstick(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn key(text: &str) -> Key {
    let mut k = Inputs::default();
    k.value("test", text);
    k.key()
}

fn kept_keys(d: &Path) -> usize {
    std::fs::read_dir(dir(d)).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "cpio")).count()
}

/// A kept key gives its bytes without building again; another key builds and is kept beside it.
#[test]
fn a_hit_gives_the_kept_bytes_without_building() {
    let d = root("hit");
    let built = AtomicUsize::new(0);
    let build = |b: &'static [u8]| {
        built.fetch_add(1, Ordering::SeqCst);
        Ok(b.to_vec())
    };
    assert_eq!(get_or_build(&d, &key("a"), || build(b"one")).unwrap(), b"one");
    assert_eq!(get_or_build(&d, &key("a"), || -> Result<Vec<u8>, String> { panic!("a hit built again") }).unwrap(), b"one");
    assert_eq!(get_or_build(&d, &key("b"), || build(b"two")).unwrap(), b"two", "another key, another build");
    assert_eq!(built.load(Ordering::SeqCst), 2);
    assert_eq!(kept_keys(&d), 2);
    unstick(&d);
}

/// A file counts by its path, size and bytes, never by its time; `content` by its bytes alone.
#[test]
fn a_file_counts_by_its_bytes_never_its_time() {
    let d = root("file");
    let (f, g) = (d.join("f"), d.join("g"));
    std::fs::write(&f, "same").unwrap();
    std::fs::write(&g, "same").unwrap();
    let by_path = |p: &Path| {
        let mut k = Inputs::default();
        k.file("f", p);
        k.key().hex
    };
    let by_bytes = |p: &Path| {
        let mut k = Inputs::default();
        k.content("f", p);
        k.key().hex
    };
    let first = by_path(&f);
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    std::fs::File::options().write(true).open(&f).unwrap().set_modified(old).unwrap();
    assert_eq!(by_path(&f), first, "a time is no input");
    assert_ne!(by_path(&g), first, "the path is one");
    assert_eq!(by_bytes(&g), by_bytes(&f), "the judging keyring: two folders, one content");
    std::fs::write(&f, "samf").unwrap();
    assert_ne!(by_path(&f), first, "one byte");
    std::fs::write(&f, "same!").unwrap();
    assert_ne!(by_path(&f), first, "the size");
    std::fs::remove_file(&f).unwrap();
    assert_ne!(by_path(&f), first, "gone");
    unstick(&d);
}

/// A tree is every file below it in order; a new file, a renamed one or a folder that is gone is a new key.
#[test]
fn a_tree_counts_every_file() {
    let d = root("tree");
    std::fs::create_dir_all(d.join("t/sub")).unwrap();
    std::fs::write(d.join("t/a"), "1").unwrap();
    std::fs::write(d.join("t/sub/b"), "2").unwrap();
    let k = || {
        let mut k = Inputs::default();
        k.tree("t", &d.join("t")).unwrap();
        k.key()
    };
    let first = k();
    assert_eq!(first.text.lines().count(), 2, "{}", first.text);
    std::fs::write(d.join("t/sub/c"), "").unwrap();
    assert_ne!(k().hex, first.hex);
    std::fs::remove_file(d.join("t/sub/c")).unwrap();
    assert_eq!(k().hex, first.hex);
    std::fs::rename(d.join("t/sub/b"), d.join("t/sub/b2")).unwrap();
    assert_ne!(k().hex, first.hex);
    std::fs::remove_dir_all(d.join("t")).unwrap();
    assert!(k().text.starts_with("absent t "));
    unstick(&d);
}

/// Never silently other bytes: a kept file cut short, changed or without a usable record is built again, and
/// what was wrong is the reason.
#[test]
fn a_kept_file_unlike_its_record_is_built_again() {
    let d = root("bad");
    let k = key("x");
    let built = AtomicUsize::new(0);
    let build = || {
        built.fetch_add(1, Ordering::SeqCst);
        Ok(vec![5u8; 1000])
    };
    get_or_build(&d, &k, build).unwrap();
    let (cpio, meta) = (dir(&d).join(format!("{}.cpio", k.hex)), dir(&d).join(format!("{}.meta", k.hex)));
    std::fs::write(&cpio, vec![5u8; 999]).unwrap();
    assert!(kept(&cpio, &meta).err().unwrap().contains("its record says 1000 bytes"));
    assert_eq!(get_or_build(&d, &k, build).unwrap(), vec![5u8; 1000]);
    let mut other = vec![5u8; 1000];
    other[500] = 6;
    std::fs::write(&cpio, &other).unwrap();
    assert!(kept(&cpio, &meta).is_err(), "same size, other bytes");
    assert_eq!(get_or_build(&d, &k, build).unwrap(), vec![5u8; 1000]);
    std::fs::write(&meta, "size twelve\n").unwrap();
    assert!(kept(&cpio, &meta).err().unwrap().contains("not a record"));
    assert_eq!(get_or_build(&d, &k, build).unwrap(), vec![5u8; 1000]);
    std::fs::remove_file(&cpio).unwrap();
    assert!(kept(&cpio, &meta).err().unwrap().contains("is gone"));
    assert_eq!(get_or_build(&d, &k, build).unwrap(), vec![5u8; 1000]);
    assert_eq!(built.load(Ordering::SeqCst), 5);
    assert_eq!(get_or_build(&d, &k, || -> Result<Vec<u8>, String> { panic!("a hit built again") }).unwrap(), vec![5u8; 1000]);
    unstick(&d);
}

/// A build that failed or warned is not kept: the next one builds again and says it again.
#[test]
fn a_failed_or_warned_build_is_not_kept() {
    let d = root("warn");
    let k = key("w");
    assert_eq!(get_or_build(&d, &k, || Err("no".to_string())), Err("no".to_string()));
    assert_eq!(get_or_build(&d, &k, || {
        warn("a test warning", &"of the build");
        Ok(b"w".to_vec())
    })
    .unwrap(), b"w");
    assert_eq!(kept_keys(&d), 0);
    assert_eq!(get_or_build(&d, &k, || Ok(b"clean".to_vec())).unwrap(), b"clean");
    assert_eq!(kept_keys(&d), 1);
    unstick(&d);
}

/// The record says the notes again on a hit.
#[test]
fn a_record_keeps_size_hash_and_notes() {
    let m = Meta { size: 3, hash: 0xab, notes: vec!["one".into(), "  two: x".into()] };
    let back = Meta::parse(&m.text()).unwrap();
    assert_eq!((back.size, back.hash, back.notes), (3, 0xab, m.notes.clone()));
    assert!(Meta::parse("size 3\nh64 zz\n").is_none() && Meta::parse("size 3\nh64 ab\nother\n").is_none());
}

/// Two chains that miss the same key at once: one builds, the other gets its bytes; one file is kept.
#[test]
fn parallel_misses_build_once() {
    let d = root("par");
    let k = key("p");
    let built = AtomicUsize::new(0);
    let start = std::sync::Barrier::new(2);
    let got: Vec<Vec<u8>> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..2)
            .map(|_| {
                s.spawn(|| {
                    start.wait();
                    get_or_build(&d, &k, || {
                        built.fetch_add(1, Ordering::SeqCst);
                        Ok(vec![9u8; 1 << 20])
                    })
                    .unwrap()
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(built.load(Ordering::SeqCst), 1);
    assert!(got.iter().all(|g| *g == vec![9u8; 1 << 20]));
    assert_eq!(kept_keys(&d), 1);
    unstick(&d);
}

/// Old keys go, the newest stay; a file a stopped run left half-written goes too.
#[test]
fn only_the_newest_keys_stay() {
    let d = root("prune");
    std::fs::create_dir_all(dir(&d)).unwrap();
    std::fs::write(dir(&d).join("dead.cpio.tmp1"), "half").unwrap();
    let keys: Vec<Key> = (0..KEEP + 2).map(|i| key(&i.to_string())).collect();
    for (i, k) in keys.iter().enumerate() {
        get_or_build(&d, k, || Ok(vec![i as u8])).unwrap();
        // Distinct ages without waiting: the record's time is what orders them.
        let t = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + i as u64);
        std::fs::File::options().write(true).open(dir(&d).join(format!("{}.meta", k.hex))).unwrap().set_modified(t).unwrap();
    }
    get_or_build(&d, &key("last"), || Ok(vec![99])).unwrap();
    assert_eq!(kept_keys(&d), KEEP);
    assert!(!dir(&d).join("dead.cpio.tmp1").exists());
    for k in &keys[..3] {
        assert!(!dir(&d).join(format!("{}.cpio", k.hex)).exists() && !dir(&d).join(format!("{}.inputs", k.hex)).exists());
    }
    assert_eq!(get_or_build(&d, &keys[KEEP + 1], || -> Result<Vec<u8>, String> { panic!("kept, yet built") }).unwrap(), vec![(KEEP + 1) as u8]);
    unstick(&d);
}

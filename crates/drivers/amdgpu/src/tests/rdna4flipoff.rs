//! Wave 47 (HG): the hang's door in front of a flip engine (`flipoff::Door`), the part of Georg's hang rule that
//! gives the firmware's picture back: on the fake pair a frame flips through the door, `give_up` orders A0 once and
//! no call reaches the pair after it; a call inside the pair is waited for before the restore; a call that does not
//! leave within `LEAVE_NS` keeps the restore from running and says so.

use crate::rdna4::dcnflip::Dcn401;
use crate::rdna4::dcnflipbus::Listed;
use crate::rdna4::dcnscan::CardScanout;
use crate::rdna4::fakeflip::{EngineClock, FlipEngine};
use crate::rdna4::fakeflippair::{self as fp, Pair};
use crate::rdna4::fakemodel::MC_BASE;
use crate::rdna4::flipoff::{Door, LEAVE_NS};
use crate::scanflip::Flips;
use crate::scanout::{Clock, reg_error_text};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use devmodel::DevError;
use devmodel::display::{DisplayDevice, Fence};
use gopfb::fbdev::flip::{FlipError, ScanoutFlip, Vblank};
use std::string::String;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

static PAIR: OnceLock<Pair> = OnceLock::new();

fn pair() -> Option<&'static CardScanout<Arc<FlipEngine>, EngineClock>> {
    PAIR.get().map(|p| &p.s)
}

static FLIPS: Flips<Listed<Arc<FlipEngine>>, EngineClock, Dcn401> = Flips::new(pair);
static DOOR: Door<Flips<Listed<Arc<FlipEngine>>, EngineClock, Dcn401>> = Door::new(&FLIPS);

#[test]
fn after_give_up_the_picture_is_back_once_and_nothing_reaches_the_pair() {
    let p = PAIR.get_or_init(|| fp::pair(|_, _| {}).expect("the pair"));
    let src = std::vec![0x00ff_00ffu32; (fp::W * fp::H) as usize];
    let d = DOOR.begin(&src, fp::W).expect("begin through the door");
    d.present(&src, fp::W, (0, 0, fp::W, fp::H)).expect("present");
    let seq = DOOR.commit().expect("commit through the door");
    DOOR.wait(seq).expect("the flip lands");
    assert!(p.shows(p.a1), "the frame did not reach scanout B: {:x?}", p.shown());
    let restores = AtomicU32::new(0);
    let r = DOOR.give_up(&EngineClock(p.e.clone()), || {
        restores.fetch_add(1, Ordering::SeqCst);
        p.s.restore().map_err(reg_error_text)
    });
    assert_eq!(r, Ok(()));
    assert_eq!(restores.load(Ordering::SeqCst), 1);
    p.e.advance(p.s.timing().period_ns());
    assert!(p.shows(MC_BASE), "A0 is not shown again: {:x?}", p.shown());
    let at = p.e.log().len();
    assert!(matches!(DOOR.begin(&src, fp::W), Err(FlipError::Off)));
    assert_eq!(DOOR.commit(), Err(FlipError::Off));
    assert_eq!(DOOR.wait(seq), Err(FlipError::Off));
    assert!(matches!(DOOR.direct_begin(), Err(FlipError::Off)));
    assert_eq!(DOOR.direct_flip(1), Err(FlipError::Off));
    assert!(DOOR.present_shown(&src, fp::W, (0, 0, 2, 2)).is_err());
    assert!(!DOOR.ready() && !DOOR.active() && DOOR.vblank().is_none() && DOOR.shown().is_none() && DOOR.direct_buffer(1).is_none());
    assert_eq!(p.e.log().len(), at, "a call after the door shut reached the display");
    assert!(p.shows(MC_BASE));
}

/// An engine whose `wait` stays inside until it is let go.
struct Stuck {
    entered: AtomicU32,
    go: AtomicBool,
    left: AtomicBool,
}

impl Stuck {
    const fn new() -> Stuck {
        Stuck { entered: AtomicU32::new(0), go: AtomicBool::new(false), left: AtomicBool::new(false) }
    }
    fn until_inside(&self) {
        let t0 = Instant::now();
        while self.entered.load(Ordering::SeqCst) == 0 {
            assert!(t0.elapsed() < Duration::from_secs(5), "the call never came inside");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl ScanoutFlip for Stuck {
    fn ready(&self) -> bool {
        true
    }
    fn active(&self) -> bool {
        true
    }
    fn present_shown(&self, _: &[u32], _: u32, _: (u32, u32, u32, u32)) -> Result<Fence, DevError> {
        Err(DevError::Unsupported)
    }
    fn begin(&self, _: &[u32], _: u32) -> Result<&dyn DisplayDevice, FlipError> {
        Err(FlipError::Busy)
    }
    fn commit(&self) -> Result<u64, FlipError> {
        Err(FlipError::Busy)
    }
    fn wait(&self, _: u64) -> Result<(), FlipError> {
        self.entered.fetch_add(1, Ordering::SeqCst);
        while !self.go.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.left.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn vblank(&self) -> Option<Vblank> {
        None
    }
}

struct StdClock(Instant);

impl Clock for StdClock {
    fn now_ns(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }
    fn sleep_ns(&self, ns: u64) {
        std::thread::sleep(Duration::from_nanos(ns));
    }
}

#[test]
fn give_up_waits_for_the_call_inside_before_the_picture() {
    static STUCK: Stuck = Stuck::new();
    static DOOR: Door<Stuck> = Door::new(&STUCK);
    let inside = std::thread::spawn(|| DOOR.wait(1));
    STUCK.until_inside();
    let letgo = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(30));
        STUCK.go.store(true, Ordering::SeqCst);
    });
    let mut left_first = None;
    let r = DOOR.give_up(&StdClock(Instant::now()), || {
        left_first = Some(STUCK.left.load(Ordering::SeqCst));
        Ok(())
    });
    assert_eq!(r, Ok(()));
    assert_eq!(left_first, Some(true), "the picture was given back while a call was inside");
    assert_eq!(inside.join().unwrap(), Ok(()));
    letgo.join().unwrap();
    assert_eq!(DOOR.wait(1), Err(FlipError::Off));
    assert_eq!(STUCK.entered.load(Ordering::SeqCst), 1, "a call after the door shut went inside");
}

#[test]
fn a_call_that_does_not_leave_keeps_the_picture_and_says_so() {
    static STUCK: Stuck = Stuck::new();
    static DOOR: Door<Stuck> = Door::new(&STUCK);
    let inside = std::thread::spawn(|| DOOR.wait(1));
    STUCK.until_inside();
    let t0 = Instant::now();
    let mut restored = false;
    let r: Result<(), String> = DOOR.give_up(&StdClock(Instant::now()), || {
        restored = true;
        Ok(())
    });
    let took = t0.elapsed();
    STUCK.go.store(true, Ordering::SeqCst);
    inside.join().unwrap().unwrap();
    let e = r.expect_err("give_up returned Ok with a call inside");
    assert!(e.contains("did not leave") && e.contains("the picture was not given back"), "{e}");
    assert!(!restored, "the restore ran under a call inside");
    assert!(took >= Duration::from_nanos(LEAVE_NS) && took < Duration::from_secs(5), "waited {took:?}");
}

/// What the hang showed, in order.
#[derive(Default)]
struct Shows(std::sync::Mutex<std::vec::Vec<String>>);

impl crate::rdna4::cardhang::Show for Shows {
    fn shut(&self) {
        self.0.lock().unwrap().push(String::from("shut"));
    }
    fn picture(&self) -> Result<(), String> {
        self.0.lock().unwrap().push(String::from("picture"));
        Ok(())
    }
    fn console(&self, line: &str) {
        self.0.lock().unwrap().push(std::format!("console {line}"));
    }
}

/// Georg's hang rule in the hang thread's order: the door shut first (no frame through the pair any more), then
/// the console's one line (so a call that does not leave cannot keep it back), then the firmware's picture.
#[test]
fn the_hang_shuts_the_door_then_writes_its_line_then_gives_the_picture_back() {
    let s = Shows::default();
    crate::rdna4::cardhang::shown(0, &s);
    let line = std::format!("console {}", crate::rdna4::hang::CONSOLE_LINE);
    assert_eq!(*s.0.lock().unwrap(), [String::from("shut"), line, String::from("picture")]);
}

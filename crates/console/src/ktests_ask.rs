//! VB-1 ktest: the report page's question takes only a real keyboard's key. Fake devices through the real sink
//! and VT thread: MCP's injected keys and a virtual-bus keyboard (as QEMU's or a program's would be) turn the
//! page and never answer; a keyboard registered like a USB one answers, but only once armed (its J before that
//! is taken: the page neither turns nor ends, and the rows say it came too early), also when the page first appears
//! after the question was asked and once more after the page came back from a console question.

use crate::evdev::{self, Caps, DeviceInfo, EV_KEY, EV_SYN, InputEvent, SYN_REPORT};
use crate::{report_page, vt};
use alloc::string::{String, ToString};
use core::sync::atomic::{AtomicU8, Ordering};
use gp_report::ask::{Back, KEY_JA, State};
use ktest::{TestResult, kassert, ktest};

/// 0: no answer yet, 1: Ja, 2: Zurück.
static GOT: AtomicU8 = AtomicU8::new(0);

fn got(yes: bool) {
    GOT.store(if yes { 1 } else { 2 }, Ordering::Release);
}

fn kbd(name: &str, bus: u16, phys: &str) -> alloc::sync::Arc<evdev::InputDevice> {
    let mut caps = Caps::default();
    // KEY_A (30): any other key, for the start question.
    caps.keys.extend([KEY_JA, gp_report::ask::KEY_ZURUECK, 30]);
    evdev::register(evdev::sink(), DeviceInfo { name: name.to_string(), phys: phys.to_string(), bus, caps, ..DeviceInfo::default() })
}

fn tap(k: &evdev::InputDevice) {
    k.emit(time::now_ns(), &[(EV_KEY, KEY_JA, 1), (EV_SYN, SYN_REPORT, 0)]);
    k.emit(time::now_ns(), &[(EV_KEY, KEY_JA, 0), (EV_SYN, SYN_REPORT, 0)]);
}

fn inject() {
    let s = evdev::sink();
    for v in [1, 0] {
        let t = time::now_ns();
        s.push(InputEvent { time_ns: t, kind: EV_KEY, code: KEY_JA, value: v, device: 0xFFFF_FF00, injected: true });
        s.push(InputEvent { time_ns: t, kind: EV_SYN, code: SYN_REPORT, value: 0, device: 0xFFFF_FF00, injected: true });
    }
}

fn settle() -> Result<(), String> {
    let end = time::now_ns() + 5_000_000_000;
    while vt::input_pending() > 0 {
        kassert!(time::now_ns() < end, "the VT did not take the events within 5 s");
        sched::sleep_ns(5_000_000);
    }
    sched::sleep_ns(100_000_000);
    Ok(())
}

fn page() -> usize {
    report_page::shown().map_or(0, |p| p.0)
}

fn real_keys_only() -> TestResult {
    let _console = crate::ktest_lease::ConsoleLease::take()?;
    let pages = (1..=6).map(|i| alloc::vec![alloc::format!("Seite {i} von 6"), String::from("Version 168 läuft. Bestätigen?")]).collect();
    // In the gate's ktest boot an earlier test's program took the screen and ended the page for the boot.
    kassert!(report_page::reopen_for_tests(), "a program holds the screen (graphics mode): no page can come up");
    GOT.store(0, Ordering::Release);
    // W65-4: the kernel may ask before the page appears (the boot screen is still up): the question is armed anew
    // when the page comes, so a key pressed as it appears answers nothing.
    report_page::set_ask(Some(State::asking(Back::To(167))), got);
    let usb = kbd("ktest ask usb kbd", evdev::BUS_USB, "ktest-usb/input0");
    let virt = kbd("ktest ask virtual kbd", evdev::BUS_VIRTUAL, "");
    let r = (|| -> TestResult {
        sched::sleep_ns(report_page::ASK_ARM_NS + 300_000_000);
        kassert!(report_page::show(pages), "the page did not come up");
        settle()?;
        tap(&usb);
        settle()?;
        kassert!(GOT.load(Ordering::Acquire) == 0, "a real J right after the page first appeared answered");
        kassert!(page() == 1, "the J as the page appeared turned the page (page {})", page());
        kassert!(report_page::early(), "the J as the page appeared was not noted for the rows");
        // The question asked anew while the page is up: armed from then on.
        report_page::set_ask(None, got);
        report_page::set_ask(Some(State::asking(Back::To(167))), got);
        tap(&usb);
        settle()?;
        kassert!(GOT.load(Ordering::Acquire) == 0, "a real J before the question was armed answered");
        kassert!(page() == 1, "the early J turned the page (page {})", page());
        kassert!(report_page::early(), "the early J was not noted for the rows");
        sched::sleep_ns(report_page::ASK_ARM_NS + 300_000_000);
        inject();
        settle()?;
        kassert!(GOT.load(Ordering::Acquire) == 0, "MCP's injected J answered");
        tap(&virt);
        settle()?;
        kassert!(GOT.load(Ordering::Acquire) == 0, "a virtual keyboard's J answered");
        kassert!(page() == 3, "injected and virtual keys did not turn the page (page {})", page());
        // W65-4: a console question hides the page past the arming; back, the question is armed anew, so the
        // first real J (a key meant for the console) answers nothing.
        kassert!(report_page::hide(0), "the page was not up for the console question");
        sched::sleep_ns(report_page::ASK_ARM_NS + 300_000_000);
        kassert!(report_page::back(0), "the page did not come back after the console question");
        tap(&usb);
        settle()?;
        kassert!(GOT.load(Ordering::Acquire) == 0, "a real J right after the page came back answered");
        kassert!(page() == 3, "the J right after the return turned the page (page {})", page());
        sched::sleep_ns(report_page::ASK_ARM_NS + 300_000_000);
        tap(&usb);
        settle()?;
        kassert!(GOT.load(Ordering::Acquire) == 1, "the real keyboard's J did not say Ja (got {})", GOT.load(Ordering::Acquire));
        kassert!(page() == 3, "the answering key turned the page too");
        Ok(())
    })();
    report_page::set_ask(None, got);
    report_page::end("ktest");
    vt::show_text();
    usb.unregister(time::now_ns());
    virt.unregister(time::now_ns());
    r
}
ktest!("gp.report.ask_real_keys", QemuOnly, real_keys_only);

/// The measurement run's start question on the text console: injected and virtual keys never answer, a real
/// key before it counts is taken and answers nothing, then J starts and any other real key says no.
fn start_question_real_keys_only() -> TestResult {
    use crate::text_ask::{self, Answer};
    let _console = crate::ktest_lease::ConsoleLease::take()?;
    let usb = kbd("ktest start usb kbd", evdev::BUS_USB, "ktest-usb/input1");
    let virt = kbd("ktest start virtual kbd", evdev::BUS_VIRTUAL, "");
    let other = |k: &evdev::InputDevice| {
        k.emit(time::now_ns(), &[(EV_KEY, 30, 1), (EV_SYN, SYN_REPORT, 0)]);
        k.emit(time::now_ns(), &[(EV_KEY, 30, 0), (EV_SYN, SYN_REPORT, 0)]);
    };
    let r = (|| -> TestResult {
        text_ask::open(&[String::from("ktest: Taste J startet")]);
        settle()?;
        tap(&usb);
        settle()?;
        kassert!(text_ask::poll().is_none(), "a real J before the question counted answered");
        sched::sleep_ns(report_page::ASK_ARM_NS + 300_000_000);
        inject();
        settle()?;
        kassert!(text_ask::poll().is_none(), "MCP's injected J answered");
        tap(&virt);
        other(&virt);
        settle()?;
        kassert!(text_ask::poll().is_none(), "a virtual keyboard answered");
        tap(&usb);
        settle()?;
        kassert!(text_ask::poll() == Some(Answer::Ja), "the real keyboard's J did not start (got {:?})", text_ask::poll());
        text_ask::close();
        text_ask::open(&[String::from("ktest: jede andere Taste bricht ab")]);
        sched::sleep_ns(report_page::ASK_ARM_NS + 300_000_000);
        other(&usb);
        settle()?;
        kassert!(text_ask::poll() == Some(Answer::Nein), "another real key did not say no (got {:?})", text_ask::poll());
        Ok(())
    })();
    text_ask::close();
    usb.unregister(time::now_ns());
    virt.unregister(time::now_ns());
    r
}
ktest!("console.start_question_real_keys", QemuOnly, start_question_real_keys_only);

/// W65-4: a console question's TIOCL_UNBLANKSCREEN hides the report page and its TIOCL_BLANKSCREEN gives it back with the new pages.
/// On the real VT (its lock, its frame): while hidden the text console is drawn and neither a page draw nor a new
/// collection paints over it; the blank brings the new pages back at the page number it had; a question whose
/// program is gone gives the page back at the VT's housekeeping; a blank with no page hidden, and an unblank or
/// blank after the page ended, change nothing.
fn unblank_hides_the_page_until_the_question_ends() -> TestResult {
    use crate::ktests_in4::{BASE, KMem};
    let _console = crate::ktest_lease::ConsoleLease::take()?;
    let call = |sub: u8| {
        let m = KMem::new();
        m.put(0, &[sub]);
        crate::vtioctl::ioctl(crate::vtioctl::TIOCLINUX, BASE, &m, None, true)
    };
    let page = |tag: &str, n: usize| (1..=n).map(|i| alloc::vec![alloc::format!("{tag} Seite {i} von {n}")]).collect::<alloc::vec::Vec<_>>();
    kassert!(report_page::reopen_for_tests(), "a program holds the screen (graphics mode): no page can come up");
    let frame = || display::snapshot().map(|s| s.2).ok_or("no frame");
    kassert!(report_page::show(page("alt", 2)), "the page did not come up");
    let r = (|| -> TestResult {
        kassert!(report_page::turn() == Some((2, 2)), "the page did not turn to its second page");
        let paged = frame()?;
        kassert!(call(4) == Some(Ok(0)), "TIOCL_UNBLANKSCREEN did not answer 0");
        kassert!(!report_page::active() && report_page::hidden(), "the page is not hidden after TIOCL_UNBLANKSCREEN");
        kassert!(vt::text_grid().is_some_and(|g| !g.2.iter().any(|l| l.contains("alt Seite"))), "the screen still shows the page, not the console");
        let console = frame()?;
        kassert!(console != paged, "TIOCL_UNBLANKSCREEN did not draw the console over the page");
        vt::draw_page(&[String::from("ktest: a page drawn while a question hides it")]);
        kassert!(frame()? == console, "a page draw painted over the question");
        kassert!(report_page::show(page("neu", 3)), "a new collection while hidden was not kept");
        kassert!(!report_page::active(), "a new collection took the screen from the question");
        kassert!(frame()? == console, "a new collection painted over the question");
        kassert!(call(4) == Some(Ok(0)), "a second TIOCL_UNBLANKSCREEN did not answer 0");
        let backs = report_page::backs();
        kassert!(call(14) == Some(Ok(0)), "TIOCL_BLANKSCREEN did not answer 0");
        kassert!(report_page::active() && report_page::backs() == backs + 1, "the page did not come back after TIOCL_BLANKSCREEN");
        kassert!(report_page::shown() == Some((2, 3)), "the page came back at {:?}, not at page 2 of the new 3", report_page::shown());
        kassert!(vt::text_grid().is_some_and(|g| g.2.iter().any(|l| l.contains("neu Seite 2 von 3"))), "the screen does not show the new pages");
        kassert!(frame()? != console, "the page was not drawn again after TIOCL_BLANKSCREEN");
        kassert!(call(14) == Some(Ok(0)) && report_page::backs() == backs + 1, "a blank with nothing hidden changed something");
        // A question of a process that is gone (no process has this pid, as in.tty.kd_mode's owner): the VT's
        // housekeeping, on the real process table, gives the page back.
        kassert!(report_page::hide(0x7FFF_FFF0), "the page was not up for the gone program's question");
        vt::reclaim();
        kassert!(report_page::active() && report_page::backs() == backs + 2, "the page stayed hidden for a program that is gone");
        report_page::end("ktest");
        kassert!(call(4) == Some(Ok(0)) && call(14) == Some(Ok(0)), "unblank and blank after the end did not answer 0");
        kassert!(!report_page::active() && !report_page::hidden(), "a question brought back a page that had ended");
        Ok(())
    })();
    report_page::end("ktest");
    vt::show_text();
    r
}
ktest!("gp.report.unblank_hides_page", QemuOnly, unblank_hides_the_page_until_the_question_ends);

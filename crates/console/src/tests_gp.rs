//! GP-ROUND: the report page's colours and its end at a program's handover (checker findings 3 and 7); W65-4: a
//! console question hides the page and gives it back. The page's state is the module's, one per process: the
//! tests that change it hold `serial` and start from no page.

extern crate std;

use crate::report_page;
use alloc::string::String;
use alloc::vec::Vec;
use gp_report::page::wrap;

#[test]
fn a_wrapped_red_row_is_red_on_every_screen_row() {
    let mut lines: Vec<String> = alloc::vec![String::from("BitsOS-Bericht                     Seite 1 von 1"), String::new(), String::from("Netzwerk")];
    let red = "  Netzwerk 5/8: Kein Datenpaket nach 30 Sekunden (gesendet 3, davon fertig 0): Karte angehalten bei Schritt 5";
    let wrapped = wrap(red, 40);
    assert!(wrapped.len() >= 3, "{wrapped:?}");
    // The mark itself lands on a continuation row: the first row is red because of it.
    assert!(!gp_report::page::must_keep(&wrapped[0]));
    lines.extend(wrapped.iter().cloned());
    let plain = wrap("  Netzwerk 4/8: Kabelverbindung steht: 1000 Mbit/s, die Gegenstelle antwortet", 40);
    lines.extend(plain.iter().cloned());
    let c = report_page::colors(&lines);
    assert_eq!(c[0], crate::FG_PROMPT, "the head");
    assert_eq!(c[2], crate::FG_PROMPT, "the group's title");
    let at = 3;
    for (i, row) in wrapped.iter().enumerate() {
        assert_eq!(c[at + i], crate::FG_ERR, "row {i} of the stopped stage: {row:?}");
    }
    for i in 0..plain.len() {
        assert_eq!(c[at + wrapped.len() + i], crate::FG, "a plain row and its continuation stay normal");
    }
}

/// The page's state is global: one test at a time changes it, from no page and no question.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    assert!(report_page::reopen_for_tests(), "a program holds the screen");
    g
}

fn pages(n: usize, tag: &str) -> Vec<Vec<String>> {
    (1..=n).map(|i| alloc::vec![alloc::format!("{tag} Seite {i} von {n}")]).collect()
}

/// The handover of the screen to a program ends the report page for good: a later show does not take it back.
#[test]
fn a_program_taking_the_screen_ends_the_page() {
    let _s = serial();
    let page = alloc::vec![alloc::vec![String::from("Seite 1 von 2")], alloc::vec![String::from("Seite 2 von 2")]];
    assert!(report_page::show(page.clone()));
    assert!(report_page::active());
    crate::vt::set_kd_mode(true, Some(4242));
    let gone = !report_page::active();
    let again = report_page::show(page);
    let turned = report_page::turn();
    crate::vt::set_kd_mode(false, None);
    assert!(gone, "the handover ended the page");
    assert!(!again, "the page does not take the screen back from the program or the shell");
    assert_eq!(turned, None, "the timer turns nothing");
}

/// VB-1: only a real keyboard's key answers the report page's question (bitsinstall's device rule).
#[test]
fn only_a_real_keyboard_answers_the_question() {
    assert!(report_page::real_key(false, crate::evdev::BUS_USB, "xhci0-4/input0", "USB HID 046d:c31c Keyboard"));
    assert!(!report_page::real_key(true, crate::evdev::BUS_USB, "xhci0-4/input0", "USB HID 046d:c31c Keyboard"), "an event MCP or a program injected");
    assert!(!report_page::real_key(false, crate::evdev::BUS_VIRTUAL, "", "ktest fake"), "a virtual device");
    assert!(!report_page::real_key(false, crate::evdev::BUS_USB, "mcp/input0", "x"), "MCP's keyboard");
    assert!(!report_page::real_key(false, crate::evdev::BUS_USB, "", "BitsOS MCP keyboard"));
}

/// W65-4: a question hides the page, keeps the pages handed over meanwhile, and gives them back at the page it was on.
#[test]
fn a_question_hides_the_page_and_gives_it_back_with_the_new_pages() {
    let _s = serial();
    assert!(report_page::show(pages(2, "alt")));
    assert_eq!(report_page::turn(), Some((2, 2)), "Georg is on the second page");
    let backs = report_page::backs();
    assert!(report_page::hide(7), "the page was on the screen");
    assert!(!report_page::active() && report_page::hidden());
    assert_eq!(report_page::lines(), None, "MCP's screen shows the question, not the page");
    assert!(report_page::show(pages(3, "neu")), "the new pages are kept for the return");
    assert!(!report_page::active(), "and not drawn over the question");
    assert_eq!(report_page::turn(), None, "the timer turns nothing while hidden");
    assert!(!report_page::key(), "a key is the question's, not the page's");
    assert!(!report_page::back(8), "another program's call gives nothing back");
    assert!(report_page::hidden());
    assert!(report_page::back(7), "the question is over");
    assert!(report_page::active() && !report_page::hidden());
    assert_eq!(report_page::shown(), Some((2, 3)), "the page number it was on");
    assert_eq!(report_page::lines(), Some(alloc::vec![String::from("neu Seite 2 von 3")]), "with what was handed over meanwhile");
    assert_eq!(report_page::backs(), backs + 1);
    assert!(!report_page::back(7), "a second call changes nothing");
    assert_eq!(report_page::backs(), backs + 1);
}

/// W65-4: the page comes back only once the last of two questions is over, and a question asked before the first page keeps it back.
#[test]
fn the_page_comes_back_after_the_last_question_only() {
    let _s = serial();
    assert!(!report_page::hide(7), "no page yet: nothing on the screen");
    assert!(!report_page::hidden(), "no page to come back with");
    assert!(report_page::show(pages(1, "a")), "the first page is the report's");
    assert!(!report_page::active() && report_page::hidden(), "it waits for the question");
    assert!(!report_page::hide(9), "a second question");
    assert!(!report_page::back(7));
    assert!(report_page::hidden(), "the second question still asks");
    assert!(report_page::back(9));
    assert!(report_page::active());
    assert!(report_page::hide(7) && report_page::back(7) && report_page::hide(7) && report_page::back(7), "hide and back again, from a page just back");
}

/// W65-4: a question whose program ended without saying it is over gives the page back; a call without a process never ends.
#[test]
fn a_question_whose_program_ended_gives_the_page_back() {
    let _s = serial();
    assert!(report_page::show(pages(1, "a")));
    assert!(report_page::hide(7));
    report_page::reclaim(&|p| p == 7);
    assert!(report_page::hidden(), "its program lives");
    report_page::reclaim(&|_| false);
    assert!(report_page::active(), "its program ended: the page is back");
    assert!(report_page::hide(0));
    report_page::reclaim(&|_| false);
    assert!(report_page::hidden(), "a call without a process (the kernel's) is never taken for ended");
    assert!(report_page::back(0));
}

/// W65-4: a handover, a key that ended the page, or a panic end it for good, also while a question hides it.
#[test]
fn an_end_while_hidden_is_for_good() {
    let _s = serial();
    assert!(report_page::show(pages(1, "a")));
    assert!(report_page::hide(7));
    crate::vt::set_kd_mode(true, Some(4242));
    crate::vt::set_kd_mode(false, None);
    let handover = (report_page::back(7), report_page::active(), report_page::hidden());
    assert!(report_page::reopen_for_tests());
    assert!(report_page::show(pages(1, "a")));
    assert!(report_page::hide(7));
    report_page::end_for_panic();
    let panic = (report_page::back(7), report_page::active());
    assert!(report_page::reopen_for_tests());
    assert!(report_page::show(pages(1, "a")));
    assert!(report_page::key(), "a key on the last page ends it");
    assert!(!report_page::hide(7), "nothing to hide");
    let key = (report_page::back(7), report_page::active(), report_page::show(pages(1, "b")));
    assert_eq!(handover, (false, false, false), "after a handover");
    assert_eq!(panic, (false, false), "after a panic");
    assert_eq!(key, (false, false, false), "after Georg's key");
}

/// W65-4: TIOCL_UNBLANKSCREEN hides the page for its caller, TIOCL_BLANKSCREEN from the same caller gives it back, from another changes nothing.
#[test]
fn the_console_calls_hide_and_give_back_the_page() {
    use crate::tests_in4::{BASE, Fake, Mem, io};
    use crate::vtioctl::TIOCLINUX;
    let _s = serial();
    let tty = crate::tty::Tty::new();
    let p = Fake::new(&[(100, 100, 100), (200, 200, 200)], 100).with_uid(0);
    let m = Mem::new();
    let call = |pid: u32, sub: u8| {
        p.be(pid);
        m.put(0, &[sub]);
        io(&tty, &p, &m, TIOCLINUX, BASE)
    };
    assert!(report_page::show(pages(1, "a")));
    assert_eq!(call(100, 4), Ok(0));
    assert!(report_page::hidden());
    assert_eq!(call(200, 14), Ok(0), "another program's blank answers 0");
    assert!(report_page::hidden(), "and gives nothing back");
    assert_eq!(call(100, 14), Ok(0));
    assert!(report_page::active(), "the asker's blank gives the page back");
    assert_eq!(call(100, 14), Ok(0), "again: nothing to give back, still 0");
    assert!(report_page::active());
}

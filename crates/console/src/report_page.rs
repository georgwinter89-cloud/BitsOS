//! GP-ROUND (plan/spec/gaming-pc.md §8): the Gaming-PC's report page on the text console. The kernel hands over the
//! pages (`gp_report::page::layout`), this module shows one of them in place of the text model, as the boot screen
//! does: log lines and the shell's output go on into the model meanwhile and appear when the page ends. Pages turn by
//! the kernel's timer (`turn`) and on any key; a key on the last page ends the page and shows the console with the
//! shell's prompt (the key itself types nothing). Only the profile gaming-pc ever calls `show`: elsewhere this
//! module stays inactive and costs one flag read per key and per redraw.
//! W65-4: a question on the text console (bitsinstall's pairing or full access, any console question) hides the
//! page while it asks (`hide`) and gives it back, with the pages the report thread handed over meanwhile, once
//! the question is over or its program ended (`back`, `reclaim`). A key, a program taking the screen or a panic
//! end the page for good, also while it is hidden.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use ksync::SpinLock;

static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The page shown (0-based).
static AT: AtomicUsize = AtomicUsize::new(0);
/// A leaf: held only to copy the pages in or out.
static PAGES: SpinLock<Vec<Vec<String>>> = SpinLock::named("console.report_page", Vec::new());
/// The page ended once (a key, or a program took the screen): a later `show` does not take the screen back.
static ENDED: AtomicBool = AtomicBool::new(false);
/// W65-4: the processes whose console question hides the page now (TIOCL_UNBLANKSCREEN; 0 for a call without a
/// process). Taken before `PAGES` where both are held, never inside it.
static HIDERS: SpinLock<Vec<u32>> = SpinLock::named("console.report_hiders", Vec::new());
/// How often the page came back after a question (the report thread renews its pairing row each time).
static BACKS: AtomicUsize = AtomicUsize::new(0);

/// VB-1: the question on the page ("Version N läuft. Bestätigen?"): its state, when a key starts to count, and
/// the kernel's answer (called on the VT's input thread: it must not wait).
struct Ask {
    state: gp_report::ask::State,
    armed_at: u64,
    answer: fn(bool),
}
static ASK: SpinLock<Option<Ask>> = SpinLock::named("console.report_ask", None);
/// A real J or Z came before the key counted (the question's rows say so until it is answered).
static EARLY: AtomicBool = AtomicBool::new(false);
/// A key counts this long after the question appeared, and again after every real key before that
/// (bitsinstall's console rule).
pub const ASK_ARM_NS: u64 = 2_000_000_000;

/// Wave 47 (row `boot-gaming-screen`, Georg decides): whether the page may take the screen now. The Gaming-PC's
/// desktop starts once its card is up, and then the desktop has the screen (its own notice asks for the version,
/// the page keeps its file and MCP's text); where no desktop comes (no card, its start stopped, a warm card) the
/// page shows as before, after the boot screen gave the screen to the text console.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// The GPU's start or the boot screen is not done: look again.
    Wait,
    Show,
    /// The desktop takes the screen: the page does not.
    Desktop,
}

/// `gpu`: what the GPU's start told the desktop; `boot_screen`: the boot screen is up (pure).
pub fn turn_for(gpu: crate::bootscreen::DesktopGpu, boot_screen: bool, now_ns: u64) -> Turn {
    use crate::bootscreen::DesktopGpu;
    match gpu {
        DesktopGpu::Up => Turn::Desktop,
        DesktopGpu::Held(t) if now_ns <= t => Turn::Wait,
        _ if boot_screen => Turn::Wait,
        // No GPU, its hold over (the desktop's start says so itself), or never told: the page.
        _ => Turn::Show,
    }
}

/// The page is on the screen (the text model is not drawn).
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Shows `pages` (or replaces the pages on screen, keeping the page number when it still exists). False when
/// the page already ended once: the screen is Georg's shell then, and the new text goes only to file and MCP.
/// While a question hides the page the pages are kept, not drawn, for its return (true).
pub fn show(pages: Vec<Vec<String>>) -> bool {
    if pages.is_empty() {
        return false;
    }
    let hiders = HIDERS.lock();
    if ENDED.load(Ordering::Acquire) {
        return false;
    }
    let n = pages.len();
    *PAGES.lock() = pages;
    if AT.load(Ordering::Acquire) >= n {
        AT.store(0, Ordering::Release);
    }
    if !hiders.is_empty() {
        return true;
    }
    if !ACTIVE.load(Ordering::Acquire) {
        rearm();
    }
    ACTIVE.store(true, Ordering::Release);
    drop(hiders);
    draw();
    true
}

/// W65-4: a console question of process `pid` must be seen (TIOCL_UNBLANKSCREEN): the page gives way until it is
/// over. True when the page was on the screen (the caller shows the text console).
pub fn hide(pid: u32) -> bool {
    let mut h = HIDERS.lock();
    if ENDED.load(Ordering::Acquire) {
        return false;
    }
    if !h.contains(&pid) {
        h.push(pid);
    }
    let was = ACTIVE.swap(false, Ordering::AcqRel);
    drop(h);
    if was {
        klog::event!(Info, "console", "report.hidden", pid = pid; "a question on the console: the page comes back after it");
    }
    was
}

/// W65-4: the question of process `pid` is over (TIOCL_BLANKSCREEN). True when the page came back (the last
/// question over, the page not ended, no program has the screen).
pub fn back(pid: u32) -> bool {
    let mut h = HIDERS.lock();
    let Some(i) = h.iter().position(|&p| p == pid) else { return false };
    h.swap_remove(i);
    resume(h, "question_over")
}

/// W65-4: the processes whose question hides the page and that ended without saying it is over (killed, crashed):
/// the page comes back once the last is gone. The VT's housekeeping calls it with the process table's word.
pub fn reclaim(alive: &dyn Fn(u32) -> bool) {
    let pids: Vec<u32> = HIDERS.lock().clone();
    // Outside the lock: the process table has locks of its own.
    let gone: Vec<u32> = pids.into_iter().filter(|&p| p != 0 && !alive(p)).collect();
    if gone.is_empty() {
        return;
    }
    let mut h = HIDERS.lock();
    h.retain(|p| !gone.contains(p));
    klog::event!(Info, "console", "report.asker_ended", pids = alloc::format!("{gone:?}"); "a program that hid the page ended without giving it back");
    resume(h, "asker_ended");
}

/// The page back on the screen when nothing hides it any more and it was not ended (also with `h` dropped).
fn resume(h: ksync::SpinLockGuard<'_, Vec<u32>>, why: &'static str) -> bool {
    if !h.is_empty() || ENDED.load(Ordering::Acquire) || PAGES.lock().is_empty() || crate::vt::graphics() {
        return false;
    }
    rearm();
    ACTIVE.store(true, Ordering::Release);
    BACKS.fetch_add(1, Ordering::AcqRel);
    drop(h);
    klog::event!(Info, "console", "report.back", reason = why);
    draw();
    true
}

/// The page's VB-1 question appears anew with the page: a J or Z counts only after the arming again, so the
/// keys Georg typed for the console question (or the shell's next command) never answer it.
fn rearm() {
    if let Some(a) = ASK.lock().as_mut()
        && matches!(a.state, gp_report::ask::State::Asking { .. })
    {
        a.armed_at = time::now_ns() + ASK_ARM_NS;
    }
}

/// W65-4: a question hides the page, which has pages to come back with and was not ended.
pub fn hidden() -> bool {
    hidden_by(&HIDERS.lock())
}

/// W65-4: the page is there: on the screen, or hidden by a question it comes back after. Taken under HIDERS,
/// which `show`, `hide`, `resume` and `end` hold while they move ACTIVE, so both halves are one moment's word;
/// only `end_for_panic` moves it without the lock (a panic takes no lock).
pub fn kept() -> bool {
    let h = HIDERS.lock();
    ACTIVE.load(Ordering::Acquire) || hidden_by(&h)
}

fn hidden_by(hiders: &[u32]) -> bool {
    !hiders.is_empty() && !ENDED.load(Ordering::Acquire) && !PAGES.lock().is_empty()
}

/// W65-4: how often the page came back after a question so far.
pub fn backs() -> usize {
    BACKS.load(Ordering::Acquire)
}

/// The next page (after the last: the first again). (page, pages) of the one shown, None when the page is not up.
pub fn turn() -> Option<(usize, usize)> {
    if !active() || crate::vt::graphics() {
        return None;
    }
    let n = PAGES.lock().len().max(1);
    let at = (AT.load(Ordering::Acquire) + 1) % n;
    AT.store(at, Ordering::Release);
    draw();
    Some((at + 1, n))
}

/// (page, pages) shown now.
pub fn shown() -> Option<(usize, usize)> {
    active().then(|| (AT.load(Ordering::Acquire) + 1, PAGES.lock().len()))
}

/// The lines of the page shown now (MCP `screen` text mode reads them while the page is up).
pub fn lines() -> Option<Vec<String>> {
    if !active() {
        return None;
    }
    PAGES.lock().get(AT.load(Ordering::Acquire)).cloned()
}

/// A key while the page is up: the next page, or after the last one the console. True when the key was taken.
pub(crate) fn key() -> bool {
    if !active() {
        return false;
    }
    let n = PAGES.lock().len();
    let at = AT.load(Ordering::Acquire);
    if at + 1 < n {
        AT.store(at + 1, Ordering::Release);
        draw();
        klog::event!(Info, "console", "report.page", page = at + 2, pages = n, by = "key");
    } else {
        end("key");
        crate::vt::show_text();
    }
    true
}

/// VB-1: the question's state (None: no question); `answer(true)` is "Ja", `answer(false)` "Zurück". The arming
/// starts when the question is asked anew.
pub fn set_ask(state: Option<gp_report::ask::State>, answer: fn(bool)) {
    let now = time::now_ns();
    if !matches!(state, Some(gp_report::ask::State::Asking { .. })) {
        EARLY.store(false, Ordering::Release);
    }
    let mut a = ASK.lock();
    *a = match (state, a.take()) {
        (None, _) => None,
        (Some(st), Some(old)) if matches!(old.state, gp_report::ask::State::Asking { .. }) && matches!(st, gp_report::ask::State::Asking { .. }) => Some(Ask { state: st, ..old }),
        (Some(st), _) => Some(Ask { state: st, armed_at: now + ASK_ARM_NS, answer }),
    };
}

/// Whether a real J or Z came too early since the question was asked.
pub fn early() -> bool {
    EARLY.load(Ordering::Acquire)
}

/// Whether a key's device is a real keyboard (pure): no event MCP or a program injected, no MCP or virtual device
/// (bitsinstall's `injected_why`, the rule of the desktop proof).
pub fn real_key(injected: bool, bus: u16, phys: &str, name: &str) -> bool {
    !injected && bus != crate::evdev::BUS_VIRTUAL && !phys.starts_with("mcp/") && !name.starts_with("BitsOS MCP")
}

/// A key press while the page and its question are up: true when it answered, or was a J or Z that came too
/// early (the key does nothing else then: the page neither turns nor ends).
pub(crate) fn answer(ev: &crate::evdev::InputEvent) -> bool {
    if !active() || ASK.lock().is_none() {
        return false;
    }
    let now = time::now_ns();
    let real = crate::evdev::devices().iter().find(|d| d.number == ev.device).is_some_and(|d| real_key(ev.injected, d.info.bus, &d.info.phys, &d.info.name));
    let mut g = ASK.lock();
    let Some(a) = g.as_mut() else { return false };
    if !real {
        klog::event!(Info, "console", "report.ask_ignored", code = ev.code, injected = ev.injected; "not a real keyboard: the question stays");
        return false;
    }
    let armed = now >= a.armed_at;
    if !armed {
        a.armed_at = now + ASK_ARM_NS;
    }
    let yes = match gp_report::ask::key(&a.state, ev.code, armed) {
        gp_report::ask::Key::Page => return false,
        gp_report::ask::Key::Early => {
            EARLY.store(true, Ordering::Release);
            drop(g);
            klog::event!(Info, "console", "report.ask_early", code = ev.code; "a real key before it counts: taken, nothing answered");
            return true;
        }
        gp_report::ask::Key::Ja => true,
        gp_report::ask::Key::Zurueck => false,
    };
    a.state = gp_report::ask::State::Confirming;
    let f = a.answer;
    drop(g);
    klog::event!(Info, "console", "report.ask_answered", yes = yes);
    f(yes);
    true
}

/// Panic/NMI path: the page off without a lock, an allocation or a log line; true when it was up (the caller
/// paints the text model over it before the panic lines, as after the boot screen).
pub fn end_for_panic() -> bool {
    ENDED.store(true, Ordering::Release);
    ACTIVE.swap(false, Ordering::AcqRel)
}

/// For the tests only (the ktests and the host tests in `tests_gp.rs`): an earlier test's program took the screen
/// and so ended the page (`end` "handover"), or an earlier test left its page or a hiding question; with the
/// console back in text mode the test starts from no page and no question. Never called otherwise.
pub(crate) fn reopen_for_tests() -> bool {
    if crate::vt::graphics() {
        return false;
    }
    ACTIVE.store(false, Ordering::Release);
    HIDERS.lock().clear();
    PAGES.lock().clear();
    ENDED.store(false, Ordering::Release);
    AT.store(0, Ordering::Release);
    true
}

/// Ends the page for good (`reason` for the log), also one a question hides; true when it was on the screen (the
/// caller shows the text console).
pub fn end(reason: &'static str) -> bool {
    let mut h = HIDERS.lock();
    ENDED.store(true, Ordering::Release);
    let hidden = !core::mem::take(&mut *h).is_empty() && !PAGES.lock().is_empty();
    let was = ACTIVE.swap(false, Ordering::AcqRel);
    drop(h);
    if was || hidden {
        klog::event!(Info, "console", "report.ended", reason = reason, hidden = hidden);
    }
    was
}

fn draw() {
    // A program has the screen: its picture is not drawn over (the page ended at the handover anyway).
    if crate::vt::graphics() {
        return;
    }
    let Some(lines) = lines() else { return };
    crate::vt::draw_page(&lines);
}

/// Colour of each page row: rows Georg must see whole in the error colour, titles bright, the rest normal. A
/// row `gp_report::page::wrap` continued (four spaces deeper than the row it belongs to) has its row's colour,
/// and the mark is looked for in the whole row, so a mark wrapped onto the continuation colours the first row too.
pub(crate) fn colors(lines: &[String]) -> Vec<u32> {
    let lead = |l: &str| l.len() - l.trim_start_matches(' ').len();
    let mut out = alloc::vec![crate::FG; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        let own = lead(&lines[i]);
        let mut j = i + 1;
        while j < lines.len() && !lines[i].trim().is_empty() && !lines[j].trim().is_empty() && lead(&lines[j]) == own + 4 {
            j += 1;
        }
        let whole: Vec<&str> = lines[i..j].iter().map(|l| l.trim()).collect();
        let c = color_of(&lines[i], &whole.join(" "), i == 0);
        out[i..j].fill(c);
        i = j;
    }
    out
}

fn color_of(row: &str, whole: &str, first: bool) -> u32 {
    if gp_report::page::must_keep(whole) {
        crate::FG_ERR
    } else if first || (!row.starts_with(' ') && !row.is_empty()) {
        crate::FG_PROMPT
    } else {
        crate::FG
    }
}

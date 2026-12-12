//! The text console's input side (IN-4, IN-6): the evdev events of the keyboard and pointer, key repeat, the
//! input and housekeeping threads. Split out of vt.rs (STB grew it past 800 lines); `super` is the screen side.

use super::*;

static STARTED: AtomicBool = AtomicBool::new(false);

/// (min, max) of ABS_X and of ABS_Y.
type AbsRange = ((i32, i32), (i32, i32));

/// What the input side keeps between events.
pub struct Input {
    pub union: KeyUnion,
    pub repeat: Repeat,
    /// Per device: (min, max) of ABS_X and ABS_Y, for scaling absolute pointers to the screen.
    abs: BTreeMap<u32, AbsRange>,
    /// Pointer motion of the report being read, applied at its SYN_REPORT (one redraw per report, not per axis).
    motion: Motion,
}

/// Collected pointer motion: relative steps and absolute targets (frame pixels).
#[derive(Clone, Copy, Default)]
struct Motion {
    dx: i64,
    dy: i64,
    x: Option<i64>,
    y: Option<i64>,
}

impl Input {
    pub fn new() -> Input {
        Input { union: KeyUnion::new(), repeat: Repeat::new(), abs: BTreeMap::new(), motion: Motion::default() }
    }

    pub fn mods(&self) -> Mods {
        let locks = evdev::sink().locks();
        let h = |c| self.union.held(c);
        Mods {
            shift: h(code::LEFTSHIFT) || h(code::RIGHTSHIFT),
            ctrl: h(code::LEFTCTRL) || h(code::RIGHTCTRL),
            alt: h(code::LEFTALT),
            altgr: h(code::RIGHTALT),
            caps: locks & (1 << evdev::LED_CAPSL) != 0,
            num: locks & (1 << evdev::LED_NUML) != 0,
        }
    }

    /// One event from the sink.
    pub fn event(&mut self, ev: &InputEvent, now: u64) {
        match ev.kind {
            EV_KEY if ev.code >= 0x100 => {} // mouse buttons: nothing on the console yet
            EV_KEY => match self.union.apply(ev) {
                // The start question of a command (the measurement run) takes every key while it stands.
                Some(true) if crate::text_ask::answer(ev) => self.repeat.stop(),
                // VB-1: J or Z of a real keyboard answers the report page's question.
                Some(true) if crate::report_page::answer(ev) => self.repeat.stop(),
                Some(true) if raw_keyboard() => self.raw_edge(ev.code, true, ev.injected, now),
                Some(false) if raw_keyboard() => {
                    self.raw_edge(ev.code, false, ev.injected, now);
                    self.repeat.release(ev.code);
                }
                Some(true) => self.press(ev.code, ev.injected, now),
                Some(false) => self.repeat.release(ev.code),
                None => {}
            },
            EV_REL => match ev.code {
                0 => self.motion.dx = self.motion.dx.saturating_add(ev.value as i64),
                1 => self.motion.dy = self.motion.dy.saturating_add(ev.value as i64),
                _ => {}
            },
            EV_ABS if ev.code <= 1 => {
                let (rx, ry) = self.abs_range(ev);
                let (w, h) = with_vt(|v| (v.width as i64, v.height as i64)).unwrap_or((1, 1));
                let (r, size) = if ev.code == 0 { (rx, w) } else { (ry, h) };
                let span = (r.1 as i64 - r.0 as i64).max(1);
                let at = (ev.value as i64 - r.0 as i64) * (size - 1) / span;
                if ev.code == 0 {
                    self.motion.x = Some(at);
                } else {
                    self.motion.y = Some(at);
                }
            }
            EV_SYN => self.flush_motion(),
            _ => {}
        }
    }

    /// Moves the pointer by what the report collected (also called when a batch of events ends without a
    /// SYN_REPORT, e.g. an injected event).
    pub fn flush_motion(&mut self) {
        let m = core::mem::take(&mut self.motion);
        if m.dx == 0 && m.dy == 0 && m.x.is_none() && m.y.is_none() {
            return;
        }
        move_pointer(|x, y, _, _| (m.x.unwrap_or(x).saturating_add(m.dx), m.y.unwrap_or(y).saturating_add(m.dy)));
    }

    /// The ABS_X/ABS_Y ranges of the event's device. MCP's injected pointer reports frame pixels (MC-3).
    fn abs_range(&mut self, ev: &InputEvent) -> AbsRange {
        if ev.injected {
            let (w, h) = with_vt(|v| (v.width, v.height)).unwrap_or((1, 1));
            return ((0, w as i32 - 1), (0, h as i32 - 1));
        }
        if let Some(r) = self.abs.get(&ev.device) {
            return *r;
        }
        let dev = evdev::devices().into_iter().find(|d| d.number == ev.device);
        let get = |c| dev.as_ref().and_then(|d| d.info.caps.abs.get(&c).map(|a| (a.min, a.max))).unwrap_or((0, 32767));
        let r = (get(0), get(1));
        self.abs.insert(ev.device, r);
        r
    }

    /// K_RAW / K_MEDIUMRAW: every key edge goes to the terminal as codes (a program reads the keyboard itself).
    fn raw_edge(&mut self, c: u16, down: bool, injected: bool, now: u64) {
        let mut b = [0u8; 8];
        let n = if kb_mode() == crate::termios::ioc::K_RAW {
            let alt = self.union.held(code::LEFTALT) || self.union.held(code::RIGHTALT);
            crate::rawkeys::raw(c, down, alt, &mut b)
        } else {
            crate::rawkeys::mediumraw(c, down, &mut b)
        };
        if n > 0 {
            crate::tty().input(&b[..n], injected, &mut |e| write_program(e));
        }
        if down {
            self.repeat_settings();
            self.repeat.press(c, injected, now);
        }
    }

    fn press(&mut self, c: u16, injected: bool, now: u64) {
        // Focus (IN-4): a program that took the screen (KD_GRAPHICS) or switched the keyboard off (K_OFF) gets
        // the keys some other way (evdev, a grab); the VT types nothing meanwhile.
        if graphics() || kb_mode() == crate::termios::ioc::K_OFF {
            self.repeat.stop();
            return;
        }
        let m = self.mods();
        if keymap::is_modifier(c) {
            return;
        }
        // DS-4: any key ends the boot screen and shows the text console (the key itself types nothing).
        if crate::bootscreen::stop("key", false) {
            self.repeat.stop();
            show_text();
            return;
        }
        // GP-ROUND: a key turns the Gaming-PC's report page, and after its last page shows the console.
        if crate::report_page::key() {
            self.repeat.stop();
            return;
        }
        if m.shift && (c == code::PAGEUP || c == code::PAGEDOWN) {
            // The newest key owns the repeat (V1, Linux): scrolling repeats nothing, so the repeat stops.
            self.repeat.stop();
            let rows = size().1.max(2) as i64 / 2;
            scroll_view(if c == code::PAGEUP { rows } else { -rows });
            return;
        }
        // STB: Alt+Up is Linux's KeyboardSignal as kbd binds it (linux-keys-bare.inc `alt keycode 103 = KeyboardSignal`,
        // loaded by Arch's de-latin1 through linux-with-alt-and-altgr.inc; the kernel's own defkeymap binds no
        // KeyboardSignal): init's switch between the user's console shell and root's.
        if m.alt && !m.ctrl && !m.altgr && c == code::UP {
            self.repeat.stop();
            crate::vtioctl::spawn_con();
            return;
        }
        let k = keymap::translate(c, &m);
        if k == Key::None {
            // A newer key that types nothing still takes the repeat over from the key held before.
            self.repeat.stop();
            return;
        }
        view_to_bottom();
        self.repeat_settings();
        self.repeat.press(c, injected, now);
        type_key(k, injected);
    }

    /// When the input thread must look again at the latest (the next repeat).
    pub fn deadline(&self) -> Option<u64> {
        self.repeat.deadline()
    }

    /// KDKBDREP's settings for the next repeat.
    fn repeat_settings(&mut self) {
        let (d, r) = crate::repeat::rate_ms();
        self.repeat.delay_ns = d as u64 * 1_000_000;
        self.repeat.rate_ns = r as u64 * 1_000_000;
    }

    /// The repeat due now, if any.
    pub fn tick(&mut self, now: u64) {
        if let Some(c) = self.repeat.due(now) {
            if raw_keyboard() {
                let mut b = [0u8; 8];
                let n = if kb_mode() == crate::termios::ioc::K_RAW {
                    crate::rawkeys::raw(c, true, self.mods().alt, &mut b)
                } else {
                    crate::rawkeys::mediumraw(c, true, &mut b)
                };
                crate::tty().input(&b[..n], false, &mut |e| write_program(e));
                return;
            }
            if graphics() || kb_mode() == crate::termios::ioc::K_OFF {
                self.repeat.stop();
                return;
            }
            let k = keymap::translate(c, &self.mods());
            if k != Key::None {
                type_key(k, false);
            }
        }
    }
}

impl Default for Input {
    fn default() -> Self {
        Self::new()
    }
}

/// The keyboard sends key codes (K_RAW, K_MEDIUMRAW) instead of characters.
fn raw_keyboard() -> bool {
    let m = kb_mode();
    m == crate::termios::ioc::K_RAW || m == crate::termios::ioc::K_MEDIUMRAW
}

/// A typed key into the line discipline; its echo onto the screen, drawn before a finished line (or Ctrl+C)
/// reaches the reader, so the monitor's answer never lands on the command's own line.
fn type_key(k: Key, injected: bool) {
    crate::tty().key_with(k, injected, &mut |echo| write_program(echo));
}

static CLIENT: ksync::Once<alloc::sync::Arc<evdev::Client>> = ksync::Once::new();

/// Events waiting for the VT (tests wait for 0).
pub fn input_pending() -> usize {
    CLIENT.get().map(|c| c.pending()).unwrap_or(0)
}

fn input_thread() {
    crate::latency::set_input_thread();
    let sink = evdev::sink();
    let client = CLIENT.get_or_init(|| sink.subscribe("vt")).clone();
    // Num Lock on at start (the keypad types digits), as most PCs leave it after POST.
    sink.set_locks(sink.locks() | 1 << evdev::LED_NUML);
    let mut st = Input::new();
    klog::event!(Info, "console", "vt.started", face = face().name());
    loop {
        let now = time::now_ns();
        let wait = st.deadline().map(|d| d.saturating_sub(now)).unwrap_or(u64::MAX).clamp(1_000_000, 1_000_000_000);
        client.wait(wait);
        if client.take_resync() {
            // Events were dropped: rebuild the held keys from the sink's own union (exact) and stop repeating.
            st.union = sink.union_snapshot();
            st.repeat.stop();
            klog::event!(Warn, "console", "vt.resync"; "input events were dropped before the VT read them; held keys rebuilt");
        }
        while let Some(ev) = client.pop() {
            let now = time::now_ns();
            crate::latency::consumed(ev.time_ns, now);
            st.event(&ev, now);
        }
        st.flush_motion();
        crate::latency::batch_done();
        st.tick(time::now_ns());
    }
}

/// How often `vt-house` looks after the evdev nodes and the owners of screen and keyboard.
const HOUSE_NS: u64 = 100_000_000;

/// IN-4's housekeeping, out of the input thread since IN-6 (that one is KernelRt and must not touch the VFS or
/// the process table): the evdev nodes once devtmpfs is there (cheap when nothing changed), and the screen and
/// keyboard back from a program that ended without giving them back.
fn house_thread() {
    loop {
        crate::evdevfs::sync();
        reclaim();
        sched::sleep_ns(HOUSE_NS);
    }
}

/// Starts the input thread and the monitor (Service level, after the drivers' init calls).
pub fn start() -> Result<(), &'static str> {
    if STARTED.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    // Normally attached by `configure` already (then this does nothing).
    crate::attach_log();
    // IN-6: keep the kernel's arrow on top of a program that keeps presenting, and time the program path.
    display::set_owner_present_hook(&(crate::pointer_over::on_owner_present as display::OwnerPresentHook));
    // B4 (IN-6): the input thread is KernelRt: it only waits on its client (bounded) and draws.
    if let Err(e) = sched::spawn("vt-input", sched::Class::KernelRt, input_thread) {
        klog::event!(Error, "console", "vt.spawn_failed", error = alloc::format!("{e:?}"));
        return Err("vt-input thread");
    }
    if let Err(e) = sched::spawn("vt-house", sched::Class::Normal, house_thread) {
        // Without it dead owners keep the screen until a KD_TEXT and new evdev nodes wait for the next sync.
        klog::event!(Error, "console", "vt.spawn_failed", thread = "vt-house", error = alloc::format!("{e:?}"));
    }
    // Key repeat for evdev readers; without it programs only lose repeats, the console keeps working.
    let _ = crate::evrepeat::start();
    crate::monitor::start()
}
kreg::initcall!(kreg::Level::Service, "console-vt", start);

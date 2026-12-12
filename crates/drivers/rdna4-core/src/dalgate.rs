//! Wave 58 (DS): the one way to the display's mailbox to the PMFW (`regmap::DAL_MESSAGE`, 51 argument, 52 answer).
//! `refuse::write_refused` refuses its three registers for every value; a `Gate` opens them for one script of
//! Linux's messages, one bus access at a time, as `dcn401_smu_send_msg_with_param` takes them (`S:`
//! display/dc/clk_mgr/dcn401/dcn401_clk_mgr_smu_msg.c:55-90): the answer register read as answered (before every
//! message, the first too: DC has no SMU_FW_INIT skip), 0 into it, the argument, the message; the answer, and the
//! argument register where Linux's caller wants a value. Moved only by what crossed the bus.
//!
//! The script is made once from the trace's messages (the caller's fixture) and checked here: each message must
//! be a question or one of Linux's here (`refuse::dal_verdict`), with an argument `refuse::dal_arg_refused` lets
//! through, and SetUclkPstateAllow 1 must stand after a `Step::Hub`, the place where the hub's watermarks go in.
//! The gate passes that message only after `hub_in_place`: the memory's p-state switching is allowed only with
//! the watermarks that make it safe. A message whose answer is not the one the script names (the trace's) ends the
//! script: nothing more goes out through this gate (the value of an OK is still read, as Linux reads it).

use crate::dalsmc::{self, msg};
use crate::refuse::{self, DalVerdict};
use crate::regmap::{self, Reg, same};
use crate::smu14::{self, Resp};
/// `NotMine` here: not a register of the display's mailbox.
pub use crate::smugate::Judged;
use alloc::vec::Vec;

/// One message as Linux sends it here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Want {
    pub msg: u16,
    pub arg: u32,
    /// The answer code the trace shows (OK; Failed for most GetDcModeMaxDpmFreq).
    pub answer: u32,
    /// ReturnHardMinStatus waiting for this clock's bit: the step is sent again until the answer has it.
    pub until: Option<u8>,
}

impl Want {
    pub const fn new(msg: u16, arg: u32, answer: u32) -> Want {
        Want { msg, arg, answer, until: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Send(Want),
    /// The hub's watermarks go in here (the caller's burst), before what follows.
    Hub,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mailbox {
    /// The answer register was not read as answered since the last message.
    Idle,
    Ready,
    Cleared,
    Argued(u32),
    Sent,
    /// Answered OK: Linux reads the argument register next.
    Value,
}

/// Why the script ended before its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answered {
    pub msg: u16,
    pub code: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gate {
    steps: Vec<Step>,
    at: usize,
    mailbox: Mailbox,
    hub: bool,
    /// The message answered otherwise than the script says, which ended it.
    pub ended: Option<Answered>,
    /// Messages that went out.
    pub sent: u32,
}

/// The three registers of the display's mailbox.
pub const REGS: [Reg; 3] = [regmap::DAL_MESSAGE, regmap::DAL_ARGUMENT, regmap::DAL_ANSWER];

impl Gate {
    /// A gate for `steps`, or why the script itself is refused.
    pub fn new(steps: Vec<Step>) -> Result<Gate, &'static str> {
        let mut hub = false;
        for s in &steps {
            match s {
                Step::Hub => hub = true,
                Step::End => return Err("a script ends by itself; End is no step of it"),
                Step::Send(w) => {
                    match refuse::dal_verdict(w.msg) {
                        DalVerdict::Question(_) | DalVerdict::Opened(_) => {}
                        DalVerdict::Never(_) => return Err("a message of the display's mailbox on the never list"),
                        _ => return Err("a message of the display's mailbox nobody reviewed"),
                    }
                    if let Some(why) = refuse::dal_arg_refused(w.msg, w.arg) {
                        return Err(why);
                    }
                    if w.msg == msg::SET_UCLK_PSTATE_ALLOW && w.arg == 1 && !hub {
                        return Err("SetUclkPstateAllow 1 before the hub's watermarks are in the script");
                    }
                    if w.until.is_some() != (w.msg == msg::RETURN_HARD_MIN_STATUS) {
                        return Err("only ReturnHardMinStatus waits for a clock's bit");
                    }
                }
            }
        }
        Ok(Gate { steps, at: 0, mailbox: Mailbox::Idle, hub: false, ended: None, sent: 0 })
    }

    /// The script's next step.
    pub fn next(&self) -> Step {
        if self.ended.is_some() {
            return Step::End;
        }
        self.steps.get(self.at).copied().unwrap_or(Step::End)
    }

    /// The hub's watermarks are in place: the script goes on past its `Hub` step. False when that is not its next.
    pub fn hub_in_place(&mut self) -> bool {
        if self.next() != Step::Hub {
            return false;
        }
        (self.hub, self.at) = (true, self.at + 1);
        true
    }

    fn want(&self) -> Option<Want> {
        match self.next() {
            Step::Send(w) => Some(w),
            _ => None,
        }
    }

    /// Whether this write is exactly Linux's next bus access.
    pub fn judge(&self, reg: Reg, value: u32) -> Judged {
        if same(reg, regmap::DAL_ANSWER) {
            if value != 0 {
                return Judged::Refused("the display mailbox's answer register is written with 0 only");
            }
            if self.want().is_none() {
                return Judged::Refused("no message of the display's mailbox is the script's next");
            }
            return match self.mailbox {
                Mailbox::Ready => Judged::Pass,
                Mailbox::Sent | Mailbox::Value => Judged::Refused("a new message while the one before has no answer"),
                _ => Judged::Refused("a new message before the answer register was read as answered"),
            };
        }
        if same(reg, regmap::DAL_ARGUMENT) {
            if self.mailbox != Mailbox::Cleared {
                return Judged::Refused("the argument before 0 went into the display mailbox's answer register");
            }
            return match self.want() {
                Some(w) if w.arg == value => Judged::Pass,
                _ => Judged::Refused("not the argument of the script's next message (the trace's)"),
            };
        }
        if same(reg, regmap::DAL_MESSAGE) {
            let Ok(m) = u16::try_from(value) else { return Judged::Refused("upper bits name no DALSMC message") };
            // By construction, whatever the script holds.
            if let DalVerdict::Never(_) = refuse::dal_verdict(m) {
                return Judged::Refused("a message of the display's mailbox on the never list");
            }
            let Mailbox::Argued(arg) = self.mailbox else { return Judged::Refused("a message before answer 0 and its argument went") };
            if let Some(why) = refuse::dal_arg_refused(m, arg) {
                return Judged::Refused(why);
            }
            if m == msg::SET_UCLK_PSTATE_ALLOW && arg == 1 && !self.hub {
                return Judged::Refused("SetUclkPstateAllow 1 before the hub's watermarks are in place");
            }
            return match self.want() {
                Some(w) if w.msg == m && w.arg == arg => Judged::Pass,
                Some(_) => Judged::Refused("not the script's next message (Linux's order here)"),
                None => Judged::Refused("the script has no message more"),
            };
        }
        Judged::NotMine
    }

    /// A register of the mailbox may be read: the answer always, the argument only where Linux reads it.
    pub fn may_read(&self, reg: Reg) -> bool {
        same(reg, regmap::DAL_ANSWER) || (same(reg, regmap::DAL_ARGUMENT) && self.mailbox == Mailbox::Value)
    }

    /// A write `judge` passed reached the card.
    pub fn wrote(&mut self, reg: Reg, value: u32) {
        if same(reg, regmap::DAL_ANSWER) {
            self.mailbox = Mailbox::Cleared;
        } else if same(reg, regmap::DAL_ARGUMENT) {
            self.mailbox = Mailbox::Argued(value);
        } else if same(reg, regmap::DAL_MESSAGE) {
            self.mailbox = Mailbox::Sent;
            self.sent += 1;
        }
    }

    fn answered(&mut self, value: Option<u32>) {
        self.mailbox = Mailbox::Idle;
        let Some(w) = self.want() else { return };
        // ReturnHardMinStatus stays the next step until the clock's bit is set (Linux's loop, S:268-283).
        if let (Some(clk), Some(v)) = (w.until, value)
            && !dalsmc::hard_min_done(v, clk)
        {
            return;
        }
        self.at += 1;
    }

    /// A read came back with `value`.
    pub fn saw_read(&mut self, reg: Reg, value: u32) {
        if same(reg, regmap::DAL_ANSWER) {
            match self.mailbox {
                Mailbox::Idle if smu14::decode(value).lets_send() => self.mailbox = Mailbox::Ready,
                Mailbox::Sent if value == 0 => {}
                Mailbox::Sent => {
                    let Some(w) = self.want() else { return };
                    // An answer that is not the script's ends it, but Linux still reads the value after an OK.
                    if value != w.answer {
                        self.ended = Some(Answered { msg: w.msg, code: value });
                    }
                    if smu14::decode(value) == Resp::Ok && dalsmc::wants_value(w.msg) {
                        self.mailbox = Mailbox::Value;
                    } else {
                        self.answered(None);
                    }
                }
                _ => {}
            }
        } else if same(reg, regmap::DAL_ARGUMENT) && self.mailbox == Mailbox::Value {
            self.answered(Some(value));
        }
    }
}

//! Wave 58 (DS): the display mailbox's gate and its refusals.
use crate::dalgate::{Gate, Judged, Step, Want};
use crate::dalsmc::{self, msg, ppclk};
use crate::refuse::{self, DalVerdict};
use crate::regmap::{DAL_ANSWER, DAL_ARGUMENT, DAL_MESSAGE, SMU_ANSWER, SMU_ARGUMENT, SMU_MESSAGE};
use alloc::vec;

/// One message through the gate as Linux sends it; the answer and, after an OK where Linux wants it, the value.
fn send(g: &mut Gate, m: u16, arg: u32, answer: u32, value: Option<u32>) {
    g.saw_read(DAL_ANSWER, 1);
    for (reg, v, what) in [(DAL_ANSWER, 0, "answer"), (DAL_ARGUMENT, arg, "argument"), (DAL_MESSAGE, u32::from(m), "message")] {
        assert_eq!(g.judge(reg, v), Judged::Pass, "{what} of {m:#x}");
        g.wrote(reg, v);
    }
    g.saw_read(DAL_ANSWER, 0);
    g.saw_read(DAL_ANSWER, answer);
    if let Some(v) = value {
        assert!(g.may_read(DAL_ARGUMENT), "Linux reads the value of {m:#x}");
        g.saw_read(DAL_ARGUMENT, v);
    }
}

/// `(clk << 16) | freq_mhz` (S:296-297).
fn hard_min(clk: u8, mhz: u16) -> u32 {
    u32::from(clk) << 16 | u32::from(mhz)
}

fn want(m: u16, arg: u32) -> Step {
    Step::Send(Want::new(m, arg, 1))
}

#[test]
fn a_script_goes_message_by_message_in_linuxs_form() {
    let mut g = Gate::new(vec![want(msg::GET_SMU_VERSION, 0), want(msg::NUM_OF_DISPLAYS, 1)]).unwrap();
    // No message before the answer register was read as answered: DC waits before the first one too.
    assert_eq!(g.judge(DAL_ANSWER, 0), Judged::Refused("a new message before the answer register was read as answered"));
    send(&mut g, msg::GET_SMU_VERSION, 0, 1, Some(0x68_5000));
    send(&mut g, msg::NUM_OF_DISPLAYS, 1, 1, None);
    assert_eq!(g.next(), Step::End);
    assert_eq!(g.sent, 2);
    g.saw_read(DAL_ANSWER, 1);
    assert_eq!(g.judge(DAL_ANSWER, 0), Judged::Refused("no message of the display's mailbox is the script's next"));
}

#[test]
fn another_argument_or_order_is_refused() {
    let mut g = Gate::new(vec![want(msg::SET_HARD_MIN_BY_FREQ, hard_min(ppclk::DCFCLK, 415))]).unwrap();
    assert_eq!(g.judge(DAL_ARGUMENT, hard_min(ppclk::DCFCLK, 415)), Judged::Refused("the argument before 0 went into the display mailbox's answer register"), "idle");
    g.saw_read(DAL_ANSWER, 1);
    assert_eq!(g.judge(DAL_ARGUMENT, hard_min(ppclk::DCFCLK, 415)), Judged::Refused("the argument before 0 went into the display mailbox's answer register"));
    g.wrote(DAL_ANSWER, 0);
    assert_eq!(g.judge(DAL_ARGUMENT, hard_min(ppclk::DCFCLK, 416)), Judged::Refused("not the argument of the script's next message (the trace's)"));
    g.wrote(DAL_ARGUMENT, hard_min(ppclk::DCFCLK, 415));
    assert_eq!(g.judge(DAL_MESSAGE, u32::from(msg::SET_DAL_DRAM_ADDR_HIGH)), Judged::Refused("not the script's next message (Linux's order here)"));
    assert_eq!(g.judge(DAL_MESSAGE, u32::from(msg::SET_MIN_DEEP_SLEEP_DCFCLK)), Judged::Refused("a clock floor that is not one of Linux's here (refuse::DAL_PINNED)"));
    assert_eq!(g.judge(DAL_MESSAGE, 0x1_0009), Judged::Refused("upper bits name no DALSMC message"));
    assert_eq!(g.judge(DAL_MESSAGE, u32::from(msg::SET_HARD_MIN_BY_FREQ)), Judged::Pass);
    g.wrote(DAL_MESSAGE, u32::from(msg::SET_HARD_MIN_BY_FREQ));
    assert_eq!(g.judge(DAL_ARGUMENT, hard_min(ppclk::DCFCLK, 415)), Judged::Refused("the argument before 0 went into the display mailbox's answer register"), "after the message");
}

#[test]
fn the_pstate_switch_needs_the_hub_first() {
    assert_eq!(Gate::new(vec![want(msg::SET_UCLK_PSTATE_ALLOW, 1)]), Err("SetUclkPstateAllow 1 before the hub's watermarks are in the script"));
    let mut g = Gate::new(vec![want(msg::SET_UCLK_PSTATE_ALLOW, 0), Step::Hub, want(msg::SET_UCLK_PSTATE_ALLOW, 1)]).unwrap();
    assert!(!g.hub_in_place(), "the hub is not the next step yet");
    send(&mut g, msg::SET_UCLK_PSTATE_ALLOW, 0, 1, None);
    assert_eq!(g.next(), Step::Hub);
    // Even with the hub's step next, a message waits for it.
    g.saw_read(DAL_ANSWER, 1);
    g.wrote(DAL_ANSWER, 0);
    g.wrote(DAL_ARGUMENT, 1);
    assert_eq!(g.judge(DAL_MESSAGE, u32::from(msg::SET_UCLK_PSTATE_ALLOW)), Judged::Refused("SetUclkPstateAllow 1 before the hub's watermarks are in place"));
    let mut g = Gate::new(vec![Step::Hub, want(msg::SET_UCLK_PSTATE_ALLOW, 1)]).unwrap();
    assert!(g.hub_in_place() && g.next() == want(msg::SET_UCLK_PSTATE_ALLOW, 1));
    send(&mut g, msg::SET_UCLK_PSTATE_ALLOW, 1, 1, None);
    assert_eq!(g.next(), Step::End);
}

#[test]
fn the_hard_min_status_repeats_until_the_clocks_bit() {
    let st = Step::Send(Want { until: Some(ppclk::UCLK), ..Want::new(msg::RETURN_HARD_MIN_STATUS, 0, 1) });
    let mut g = Gate::new(vec![st, want(msg::NUM_OF_DISPLAYS, 1)]).unwrap();
    send(&mut g, msg::RETURN_HARD_MIN_STATUS, 0, 1, Some(0x7c0));
    assert_eq!(g.next(), st, "UCLK's bit 2 not set: Linux asks again");
    send(&mut g, msg::RETURN_HARD_MIN_STATUS, 0, 1, Some(0x7c4));
    assert_eq!(g.next(), want(msg::NUM_OF_DISPLAYS, 1));
    assert_eq!(Gate::new(vec![Step::Send(Want { until: Some(2), ..Want::new(msg::NUM_OF_DISPLAYS, 1, 1) })]), Err("only ReturnHardMinStatus waits for a clock's bit"));
}

#[test]
fn an_answer_that_is_not_the_traces_ends_the_script() {
    let mut g = Gate::new(vec![Step::Send(Want::new(msg::GET_DC_MODE_MAX_DPM_FREQ, 9 << 16, 0xFF)), want(msg::NUM_OF_DISPLAYS, 1)]).unwrap();
    send(&mut g, msg::GET_DC_MODE_MAX_DPM_FREQ, 9 << 16, 0xFF, None);
    assert_eq!(g.next(), want(msg::NUM_OF_DISPLAYS, 1), "Failed is the trace's answer there: the script goes on");
    send(&mut g, msg::NUM_OF_DISPLAYS, 1, 0xFD, None);
    assert_eq!(g.next(), Step::End);
    assert_eq!(g.ended.map(|a| (a.msg, a.code)), Some((msg::NUM_OF_DISPLAYS, 0xFD)));
}

#[test]
fn a_new_message_waits_for_the_answer_and_the_value() {
    let mut g = Gate::new(vec![want(msg::GET_SMU_VERSION, 0), want(msg::GET_DRIVER_IF_VERSION, 0)]).unwrap();
    g.saw_read(DAL_ANSWER, 1);
    for (r, v) in [(DAL_ANSWER, 0), (DAL_ARGUMENT, 0), (DAL_MESSAGE, 2)] {
        g.wrote(r, v);
    }
    assert!(!g.may_read(DAL_ARGUMENT), "no value before the answer");
    g.saw_read(DAL_ANSWER, 0);
    assert_eq!(g.judge(DAL_ANSWER, 0), Judged::Refused("a new message while the one before has no answer"));
    g.saw_read(DAL_ANSWER, 1);
    assert_eq!(g.judge(DAL_ANSWER, 0), Judged::Refused("a new message while the one before has no answer"), "Linux reads the value first");
    g.saw_read(DAL_ARGUMENT, 0x68_5000);
    assert_eq!(g.judge(DAL_ANSWER, 0), Judged::Refused("a new message before the answer register was read as answered"));
    assert_eq!(g.judge(DAL_ANSWER, 1), Judged::Refused("the display mailbox's answer register is written with 0 only"));
}

#[test]
fn the_never_list_and_the_unreviewed_stay_shut_whatever_the_script() {
    for (m, _) in refuse::DAL_NEVER {
        assert_eq!(Gate::new(vec![want(m, 0)]), Err("a message of the display's mailbox on the never list"));
    }
    for m in [0x01, 0x07, 0x0F, 0x11, 0x12, 0x16, 0x17, 0x1B] {
        assert_eq!(refuse::dal_verdict(m), DalVerdict::NotReviewed, "{m:#x}");
        assert_eq!(Gate::new(vec![want(m, 0)]), Err("a message of the display's mailbox nobody reviewed"));
    }
    // A written never-message is refused even when the script's next is something else.
    let mut g = Gate::new(vec![want(msg::NUM_OF_DISPLAYS, 1)]).unwrap();
    g.saw_read(DAL_ANSWER, 1);
    g.wrote(DAL_ANSWER, 0);
    g.wrote(DAL_ARGUMENT, 1);
    for (m, _) in refuse::DAL_NEVER {
        assert_eq!(g.judge(DAL_MESSAGE, u32::from(m)), Judged::Refused("a message of the display's mailbox on the never list"));
    }
}

#[test]
fn the_arguments_keep_linuxs_shape() {
    assert!(refuse::dal_arg_refused(msg::TRANSFER_TABLE_DRAM2SMU, dalsmc::TABLE_WATERMARKS).is_none());
    for table in [0, 1, 8, 9] {
        assert!(refuse::dal_arg_refused(msg::TRANSFER_TABLE_DRAM2SMU, table).is_some(), "table {table}: OverDrive and the PPTable never go");
    }
    for c in [ppclk::GFXCLK, ppclk::SOCCLK, ppclk::UCLK, ppclk::FCLK, ppclk::DPREFCLK, ppclk::DISPCLK, ppclk::DCFCLK] {
        assert!(refuse::dal_arg_refused(msg::SET_HARD_MIN_BY_FREQ, hard_min(c, 300)).is_some(), "clock {c}");
    }
    assert!(refuse::dal_arg_refused(msg::SET_UCLK_PSTATE_ALLOW, 2).is_some());
    assert!(refuse::dal_arg_refused(msg::NUM_OF_DISPLAYS, 5).is_some());
    assert!(refuse::dal_arg_refused(msg::GET_SMU_VERSION, 1).is_some());
    assert!(refuse::dal_arg_refused(msg::GET_DPM_FREQ_BY_INDEX, 0x0009_0100).is_some());
    for c in [ppclk::UCLK, ppclk::FCLK, ppclk::DISPCLK, ppclk::DPPCLK, ppclk::DCFCLK, ppclk::DTBCLK] {
        assert!(refuse::dal_arg_refused(msg::GET_DC_MODE_MAX_DPM_FREQ, u32::from(c) << 16).is_none(), "clock {c}");
    }
    assert!(refuse::dal_arg_refused(msg::GET_DC_MODE_MAX_DPM_FREQ, 0x0009_0001).is_some(), "no level in a DC-mode question");
    assert!(refuse::dal_arg_refused(msg::GET_DC_MODE_MAX_DPM_FREQ, u32::from(ppclk::DTBCLK + 1) << 16).is_some(), "a clock past PPCLK_e's display ones");
    assert!(refuse::dal_arg_refused(msg::SET_DAL_DRAM_ADDR_LOW, 0x2d_2000).is_none());
    assert!(refuse::dal_arg_refused(msg::SET_DAL_DRAM_ADDR_LOW, 0x2d_2010).is_some(), "the table on a page");
    assert_eq!(Gate::new(vec![want(msg::SET_HARD_MIN_BY_FREQ, hard_min(ppclk::GFXCLK, 2970))]), Err("a clock floor that is not one of Linux's here (refuse::DAL_PINNED)"));
}

/// Every clock floor goes only with one of Linux's values, and every one of them is a message that sets a floor.
#[test]
fn the_clock_floors_are_pinned_to_linuxs_values() {
    for (m, arg, what) in refuse::DAL_PINNED {
        assert!(refuse::dal_arg_refused(m, arg).is_none(), "{what}");
        assert!(refuse::dal_arg_refused(m, arg + 1).is_some(), "{what} + 1");
        assert!(refuse::dal_arg_refused(m, arg - 1).is_some(), "{what} - 1");
        assert!(matches!(refuse::dal_verdict(m), DalVerdict::Opened(_)));
    }
    for m in [msg::SET_HARD_MIN_BY_FREQ, msg::SET_MIN_DEEP_SLEEP_DCFCLK, msg::ACTIVE_UCLK_FCLK, msg::IDLE_UCLK_FCLK] {
        for arg in [0, 1, u32::MAX, 0x0222_FFFF, 0x0009_0FFF] {
            assert!(refuse::dal_arg_refused(m, arg).is_some(), "{m:#x} {arg:#x}");
        }
    }
}

/// The PMFW answers OK where the trace shows Failed (a PMFW with DC-mode limits): the script ends, and Linux's
/// read of the value after an OK is still let through, nothing after it.
#[test]
fn an_ok_where_the_trace_failed_ends_the_script_after_its_value() {
    let mut g = Gate::new(vec![Step::Send(Want::new(msg::GET_DC_MODE_MAX_DPM_FREQ, 9 << 16, 0xFF)), want(msg::NUM_OF_DISPLAYS, 1)]).unwrap();
    send(&mut g, msg::GET_DC_MODE_MAX_DPM_FREQ, 9 << 16, 1, Some(1200));
    assert_eq!(g.ended.map(|a| (a.msg, a.code)), Some((msg::GET_DC_MODE_MAX_DPM_FREQ, 1)));
    assert_eq!(g.next(), Step::End);
    assert!(!g.may_read(DAL_ARGUMENT), "one read of the value, no second");
    g.saw_read(DAL_ANSWER, 1);
    assert_eq!(g.judge(DAL_ANSWER, 0), Judged::Refused("no message of the display's mailbox is the script's next"));
}

#[test]
fn the_two_mailboxes_never_share_a_number_table() {
    // The same number means another message on each mailbox; neither gate judges the other's registers.
    assert_eq!(refuse::dal_verdict(0x0E), DalVerdict::Opened("NumOfDisplays"));
    assert_eq!(refuse::smu_verdict(0x0E), refuse::Verdict::Start("SetDriverDramAddrHigh"));
    assert_eq!(refuse::dal_verdict(0x13), DalVerdict::Never("SetWorstCaseUclkLatency"));
    assert_eq!(refuse::smu_verdict(0x13), refuse::Verdict::Never("TransferTableDram2Smu"));
    let g = Gate::new(vec![want(msg::NUM_OF_DISPLAYS, 1)]).unwrap();
    for r in [SMU_ANSWER, SMU_ARGUMENT, SMU_MESSAGE] {
        assert_eq!(g.judge(r, 0), Judged::NotMine, "{}", r.name);
    }
    let smu = crate::smugate::Gate::new(crate::smuseq::Script::new(crate::smuseq::Tables { driver_mc: 0, tools_mc: 0 }, (4, 16)));
    for r in [DAL_ANSWER, DAL_ARGUMENT, DAL_MESSAGE] {
        assert_eq!(smu.judge(r, 0), crate::smugate::Judged::NotMine, "{}", r.name);
    }
    for (m, _) in refuse::DAL_QUESTIONS.iter().chain(refuse::DAL_OPENED.iter()).chain(refuse::DAL_NEVER.iter()) {
        assert!(*m < dalsmc::MESSAGE_COUNT);
    }
    let mut all: alloc::vec::Vec<u16> = refuse::DAL_QUESTIONS.iter().chain(refuse::DAL_OPENED.iter()).chain(refuse::DAL_NEVER.iter()).map(|(m, _)| *m).collect();
    let n = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), n, "no DALSMC message on two lists");
}

#[test]
fn the_three_registers_are_refused_without_the_gate() {
    for r in [DAL_ANSWER, DAL_ARGUMENT, DAL_MESSAGE] {
        for v in [0, 1, 0x0E, 0x1A, u32::MAX] {
            assert!(refuse::write_refused(r, v).is_some(), "{} {v:#x}", r.name);
        }
    }
}

#[test]
fn the_watermark_table_is_linuxs() {
    let t = dalsmc::wm_table();
    assert_eq!(t.len(), 112);
    assert_eq!(&t[..12], &[0, 0, 0, 0, 0, 0, 0, 0, 2, 1, 0, 0], "WM_A a clock range, WM_B unused, WM_1A the dummy p-state");
    assert!(t[12..].iter().all(|b| *b == 0));
}

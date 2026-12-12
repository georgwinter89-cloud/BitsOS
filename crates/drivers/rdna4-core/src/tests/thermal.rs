//! Wave 44: the thermal handler's rules and its gate (`thm14`, `thmgate`, `metrics14`), each refusal shown by
//! doing what Linux's handler would not do.

use crate::metrics14::{self, Temps};
use crate::regmap::{SMU_ANSWER, SMU_ARGUMENT, SMU_MESSAGE};
use crate::thm14::{self, Source};
use crate::thmgate::{Action, Gate, Power};

#[test]
fn the_three_sources_are_linuxs_and_no_other() {
    assert_eq!(Source::of(0x0f, 0), Some(Source::High));
    assert_eq!(Source::of(0x0f, 1), Some(Source::Low));
    assert_eq!(Source::of(0x1f, 0xfe), Some(Source::Smu));
    for (c, s) in [(0x0f, 2), (0x0f, 5), (0x0f, 0xfe), (0x1f, 0), (0x1f, 3), (0x1e, 0xfe), (0x0a, 0)] {
        assert_eq!(Source::of(c, s), None, "client {c:#x} source {s:#x}");
    }
    for s in Source::ALL {
        assert_eq!(Source::of(s.ids().0, s.ids().1), Some(s));
    }
}

#[test]
fn the_handlers_arithmetic_is_linuxs() {
    // INT_ACK set, every other bit kept.
    assert_eq!(thm14::ack(0), 0x100);
    assert_eq!(thm14::ack(0x8000_0001), 0x8000_0101);
    // INTH replaced, the trigger's mask cleared, the rest kept: the trace's value with 118 -> 123.
    assert_eq!(thm14::rearm(0xb8ff_0076, 123), 0xb8ff_007b);
    assert_eq!(thm14::rearm(0xbcff_0076, 118), 0xb8ff_0076);
    assert_eq!(thm14::rearm(0, 0x1_23), 0x23);
    assert_eq!(thm14::high_fan_abnormal(118, 5), 123);
    assert_eq!(thm14::high_fan_abnormal(118, -10), 108);
    assert_eq!(thm14::high_fan_abnormal(250, 10), 255);
    // A negative sum wraps in Linux's u32 and so ends at 255.
    assert_eq!(thm14::high_fan_abnormal(3, -10), 255);
    assert_eq!(thm14::high_fan_recovery(118), 118);
    assert_eq!(thm14::high_fan_recovery(300), 255);
}

#[test]
fn the_software_ctf_check_powers_off_in_every_case_but_one() {
    // Linux's only "nothing": a limit, a read, and below it (amdgpu_smu.c:1318-1323).
    assert!(!thm14::swctf_powers_off(118, Some(117_999)));
    assert!(!thm14::swctf_powers_off(118, Some(0)));
    assert!(thm14::swctf_powers_off(118, Some(118_000)));
    assert!(thm14::swctf_powers_off(118, Some(130_000)));
    assert!(thm14::swctf_powers_off(118, None));
    assert!(thm14::swctf_powers_off(0, Some(20_000)));
    assert!(thm14::swctf_powers_off(0, None));
}

fn ack(g: &mut Gate, read: u32) -> Result<(), &'static str> {
    g.saw_read(thm14::MP1_IH_SW_INT_CTRL, read);
    g.judge(thm14::MP1_IH_SW_INT_CTRL, thm14::ack(read))?;
    g.wrote(thm14::MP1_IH_SW_INT_CTRL, thm14::ack(read));
    Ok(())
}

#[test]
fn an_acknowledge_is_a_read_and_linuxs_change_of_it() {
    let mut g = Gate::new(Action::Ack { ctx: 3, high: None });
    // Not before the read, not another value.
    assert!(g.judge(thm14::MP1_IH_SW_INT_CTRL, 0x100).is_err());
    g.saw_read(thm14::MP1_IH_SW_INT_CTRL, 0x2);
    assert!(g.judge(thm14::MP1_IH_SW_INT_CTRL, 0x100).is_err());
    assert!(g.judge(thm14::MP1_IH_SW_INT_CTRL, 0x103).is_err());
    assert!(g.judge(thm14::MP1_IH_SW_INT_CTRL, 0x102).is_ok());
    g.wrote(thm14::MP1_IH_SW_INT_CTRL, 0x102);
    assert!(g.done());
    // Another context: no threshold moves, nothing more passes.
    assert!(g.judge(thm14::THERMAL_INT_CTRL, 0).is_err());
    assert!(g.judge(thm14::MP1_IH_SW_INT_CTRL, 0x102).is_err());
}

#[test]
fn a_fan_case_moves_the_upper_threshold_after_the_acknowledge_only() {
    let mut g = Gate::new(Action::Ack { ctx: thm14::CTX_FAN_ABNORMAL, high: Some(123) });
    g.saw_read(thm14::THERMAL_INT_CTRL, 0xb8ff_0076);
    assert!(g.judge(thm14::THERMAL_INT_CTRL, 0xb8ff_007b).is_err(), "before the acknowledge");
    ack(&mut g, 0).unwrap();
    assert!(g.judge(thm14::THERMAL_INT_CTRL, 0xb8ff_007b).is_err(), "before its own read");
    g.saw_read(thm14::THERMAL_INT_CTRL, 0xbcff_0076);
    assert!(g.judge(thm14::THERMAL_INT_CTRL, 0xbcff_007b).is_err(), "the trigger's mask kept");
    assert!(g.judge(thm14::THERMAL_INT_CTRL, 0xb8ff_0080).is_err(), "another limit");
    assert!(g.judge(thm14::THERMAL_INT_CTRL, 0xb8ff_007b).is_ok());
    g.wrote(thm14::THERMAL_INT_CTRL, 0xb8ff_007b);
    assert!(g.done());
}

/// The sensors' read on the bus as `smu14::send` puts it: `Err` names the refused write.
fn metrics(g: &mut Gate, arg: u32, m: u32) -> Result<(), &'static str> {
    g.saw_read(SMU_ANSWER, 1);
    for (reg, v) in [(SMU_ANSWER, 0), (SMU_ARGUMENT, arg), (SMU_MESSAGE, m)] {
        g.judge(reg, v)?;
        g.wrote(reg, v);
    }
    Ok(())
}

#[test]
fn the_sensors_read_is_one_message_with_one_argument() {
    let mut g = Gate::new(Action::Metrics);
    assert!(g.judge(SMU_ANSWER, 0).is_err(), "before the answer register read as answered");
    metrics(&mut g, 5, 0x12).unwrap();
    assert!(!g.may_read_table(), "before the answer");
    g.saw_read(SMU_ANSWER, 0);
    g.saw_read(SMU_ANSWER, 1);
    assert!(g.may_read_table() && g.done());
    // Nothing more: no second message.
    assert!(g.judge(SMU_ANSWER, 0).is_err());
    for (arg, m) in [(8, 0x12), (1, 0x12), (0x300, 0x12), (0x10005, 0x12), (5, 0x13), (5, 0x0D), (5, 0x32), (0x14b, 0x32), (5, 0x06)] {
        let mut g = Gate::new(Action::Metrics);
        assert!(metrics(&mut g, arg, m).is_err(), "argument {arg:#x} message {m:#x}");
    }
    // A failed answer gives no table.
    let mut g = Gate::new(Action::Metrics);
    metrics(&mut g, 5, 0x12).unwrap();
    g.saw_read(SMU_ANSWER, 0xFF);
    assert!(g.done() && !g.may_read_table());
}

#[test]
fn no_action_opens_a_never_message_or_anything_else() {
    let power = [Power::AllowGfxOff, Power::DisallowGfxOff].map(Action::Power);
    for a in [Action::Metrics, Action::Ack { ctx: 8, high: Some(118) }, Action::Ack { ctx: 2, high: None }].into_iter().chain(power) {
        let mut g = Gate::new(a);
        g.saw_read(SMU_ANSWER, 1);
        g.saw_read(thm14::MP1_IH_SW_INT_CTRL, 0);
        for m in crate::refuse::SMU_NEVER.iter().map(|(m, _)| u32::from(*m)) {
            assert_eq!(g.judge(SMU_MESSAGE, m), Err("an SMU message on the never list"), "{a:?} {m:#x}");
        }
        for r in [thm14::THERMAL_INT_ENA, thm14::MP1_IH_SW_INT, crate::regmap::RSMU_INDEX, crate::regmap::PSP_C2PMSG_64] {
            assert_eq!(g.judge(r, 0), Err("the thermal handler writes nothing else"), "{a:?} {}", r.name);
        }
    }
    // The acknowledge reads nothing but its registers; the read nothing but the answer.
    assert!(!Gate::new(Action::Ack { ctx: 2, high: None }).may_read(thm14::THERMAL_INT_CTRL));
    assert!(Gate::new(Action::Ack { ctx: 8, high: Some(1) }).may_read(thm14::THERMAL_INT_CTRL));
    assert!(!Gate::new(Action::Metrics).may_read(thm14::MP1_IH_SW_INT_CTRL));
}

#[test]
fn a_metrics_table_reads_by_its_documented_fields() {
    let t = Temps { edge: 41, hotspot: 55, mem: 48, counter: 7, ..Temps::default() };
    let mut b = std::vec![0u8; metrics14::METRICS_BYTES];
    metrics14::synthetic(&t, &mut b);
    let r = metrics14::parse(&b).unwrap();
    assert_eq!((r.edge, r.hotspot, r.mem, r.counter, r.hotspot_milli()), (41, 55, 48, 7, 55_000));
    assert_eq!((b[140], b[142], b[148]), (41, 55, 48));
    assert!(!r.all_zero());
    assert!(metrics14::parse(&b[..metrics14::METRICS_BYTES - 1]).is_err());
    assert!(metrics14::parse(&std::vec![0u8; metrics14::METRICS_BYTES]).unwrap().all_zero());
}

/// Wave 46: the sensors' fields, and Linux's choice of the clock before or after deep sleep at 5 %.
#[test]
fn the_sensors_fields_read_where_linux_reads_them() {
    use metrics14::Metrics;
    let m = Metrics { temps: Temps { edge: 41, ..Temps::default() }, uclk_now: 456, gfxclk_pre_ds: 1660, gfxclk_post_ds: 69, gfx_activity: 5, uclk_activity: 3, socket_power: 26, vddgfx: 497, ..Metrics::default() };
    let mut b = std::vec![0u8; metrics14::METRICS_BYTES];
    metrics14::synthetic_metrics(&m, &mut b);
    let r = metrics14::parse_metrics(&b).unwrap();
    assert_eq!(r, Metrics { temps: Temps { all: r.temps.all, ..m.temps }, ..m });
    assert_eq!((u32::from_le_bytes([b[8], b[9], b[10], b[11]]), b[124], b[136], u16::from_le_bytes([b[108], b[109]])), (456, 5, 26, 497));
    assert_eq!(r.gfxclk(), 69);
    assert_eq!(Metrics { gfx_activity: 6, ..r }.gfxclk(), 1660);
    assert!(metrics14::parse_metrics(&b[..metrics14::METRICS_BYTES - 1]).is_err());
}

/// Wave 50: the fields of `smu_v14_0_2_get_gpu_metrics` the journal's idle power reads, at their documented places
/// (the offsets themselves are the C compiler's, tests/pptable_offsets.rs), and the throttle status as Linux
/// folds the percentages into bits.
#[test]
fn the_idle_power_fields_read_where_gpu_metrics_reads_them() {
    use metrics14::Metrics;
    // Linux's idle on this card (plan/hw/gaming-pc-gpu-2026-11-18/amdgpu_pm_info.txt): 26 W, 69 MHz, 456 MHz.
    let m = Metrics {
        temps: Temps { edge: 38, hotspot: 41, mem: 50, ..Temps::default() },
        socket_power: 26,
        board_power: 31,
        gfxclk_now: 70,
        socclk_now: 960,
        fclk_now: 1400,
        dcfclk_now: 238,
        gfxclk_target: 2970,
        fclk_post_ds: 300,
        memclk_pre_ds: 1258,
        memclk_post_ds: 456,
        uclk_activity: 2,
        vcn_activity: 0,
        pcie_rate: 4,
        pcie_width: 16,
        fan_pwm: 0,
        fan_rpm: 0,
        throttle: 1 << 14 | 1 << 1,
        ..Metrics::default()
    };
    let mut b = std::vec![0u8; metrics14::METRICS_BYTES];
    metrics14::synthetic_metrics(&m, &mut b);
    let r = metrics14::parse_metrics(&b).unwrap();
    assert_eq!(r, Metrics { temps: Temps { all: r.temps.all, counter: 0, ..m.temps }, ..m });
    assert_eq!((u16::from_le_bytes([b[138], b[139]]), b[166], b[167], u32::from_le_bytes([b[0], b[1], b[2], b[3]])), (31, 4, 16, 70));
    // Any percentage counts, not only 100 (`? 1U << i : 0`).
    b[metrics14::THROTTLING_PERCENTAGE + 2] = 37;
    assert_eq!(metrics14::throttler_status(&b), 1 << 14 | 1 << 2 | 1 << 1);
    assert_eq!((metrics14::THROTTLER_NAMES[14], metrics14::THROTTLER_NAMES[1]), ("PPT0", "TEMP_HOTSPOT"));
    // The memory clock as gpu_metrics picks it: after deep sleep at or below 5 % of UCLK activity.
    assert_eq!((r.memclk(), Metrics { uclk_activity: 6, ..r }.memclk()), (456, 1258));
}

/// Wave 50: each power message passes only with Linux's argument, alone, and once; the gate names nothing else.
#[test]
fn a_power_message_passes_only_with_linuxs_argument() {
    for (p, m, arg) in [(Power::AllowGfxOff, 0x28, 0), (Power::DisallowGfxOff, 0x29, 0)] {
        let mut g = Gate::new(Action::Power(p));
        metrics(&mut g, arg, m).unwrap_or_else(|e| panic!("{p:?}: {e}"));
        assert!(!g.done());
        g.saw_read(SMU_ANSWER, 1);
        assert!(g.done() && !g.may_read_table(), "{p:?}");
        assert!(g.judge(SMU_ANSWER, 0).is_err(), "{p:?}: a second message");
        // Another argument, another message, the metrics' transfer: refused.
        for (a, msg) in [(arg ^ 1, m), (arg, m ^ 1), (5, 0x12), (arg, 0x32), (arg, 0x1B), (arg, 0x0A), (arg, 0x08), (arg, 0x24)] {
            let mut g = Gate::new(Action::Power(p));
            assert!(metrics(&mut g, a, msg).is_err(), "{p:?} argument {a:#x} message {msg:#x}");
        }
    }
    // The feature switches and the workload mask of a power profile are sent by nothing: nobody reviewed them.
    for m in [0x08, 0x09, 0x24] {
        assert_eq!(crate::refuse::smu_verdict(m), crate::refuse::Verdict::NotReviewed, "{m:#x}");
    }
    // SetPptLimit and the other never messages stay refused under a power gate too (the loop above holds them by
    // name); a power message under the metrics' gate is refused as well.
    assert!(metrics(&mut Gate::new(Action::Metrics), 0, 0x28).is_err());
    assert!(metrics(&mut Gate::new(Action::Power(Power::AllowGfxOff)), 0x14B, 0x32).is_err());
}

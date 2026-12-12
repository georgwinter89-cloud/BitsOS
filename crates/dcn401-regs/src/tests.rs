//! The generated numbers against ones read by hand in Linux 7.3.1's dcn_4_1_0 headers (file:line in each comment),
//! against the card's measured DMU bases, and against the dwords of Linux's own trace of the card (every DCN name
//! of the fixtures under amdgpu's rdna4/linuxseq).

use crate::dcn_4_1_0 as d;
use crate::*;
use rdna4_core::ipfacts::{TABLE, find, hw};
use std::collections::BTreeMap;
use std::string::String;
use std::vec::Vec;

fn bases() -> &'static [u32] {
    find(&TABLE, hw::DMU, 0).expect("the card has a display").bases
}

#[test]
fn hand_checked_offsets() {
    // (register, base index, dword): include/asic_reg/dcn/dcn_4_1_0_offset.h:<line>.
    for (r, base, off) in [
        (d::OTG0_OTG_CONTROL, 2, 0x1b43),                             // :8577
        (d::OTG0_OTG_H_TIMING_CNTL, 2, 0x1b2e),                       // :8537
        (d::DIG0_DIG_FE_CNTL, 2, 0x2093),                             // :9693
        (d::HUBP0_DCHUBP_CNTL, 2, 0x05f4),                            // :2114
        (d::HUBPREQ0_DCSURF_PRIMARY_SURFACE_ADDRESS, 2, 0x060a),      // :2156
        (d::HUBPREQ0_DCSURF_PRIMARY_SURFACE_ADDRESS_HIGH, 2, 0x060b), // :2158
        (d::ODM0_OPTC_DATA_SOURCE_SELECT, 2, 0x1acb),                 // :8443
        (d::MPCC0_MPCC_OPP_ID, 3, 0x0002),                            // :5302
        (d::CC_DC_PIPE_DIS, 2, 0x00ca),                               // :423
        (d::DMCUB_CNTL, 2, 0x01f6),                                   // :715
        (d::OTG_PIXEL_RATE_DIV, 1, 0x006f),                           // :78
        (d::DP_DTO0_PHASE, 1, 0x0081),                                // :112
        (d::DP_DTO0_MODULO, 1, 0x0082),                               // :114
        (d::HPO_TOP_HW_CONTROL, 3, 0x0e44),                           // :12725
        (d::PHYPLLE_PIXCLK_RESYNC_CNTL, 1, 0x004c),                   // :42-43, the BASE_IDX written twice
    ] {
        assert_eq!((r.base_idx, r.offset), (base, off), "{}", r.name);
    }
    // dcn_4_1_0_sh_mask.h:26941/26948, :26946/26953, :26947/26954, :26534/26540, :26793/26796, :298/306, :7196/7214.
    assert_eq!(d::f::OTG0_OTG_CONTROL__OTG_MASTER_EN, Field::new(0, 0x1));
    assert_eq!(d::f::OTG0_OTG_CONTROL__OTG_CURRENT_MASTER_EN_STATE, Field::new(16, 0x1_0000));
    assert_eq!(d::f::OTG0_OTG_CONTROL__OTG_OUT_MUX, Field::new(20, 0x30_0000));
    assert_eq!(d::f::ODM0_OPTC_DATA_SOURCE_SELECT__OPTC_SEG0_SRC_SEL, Field::new(16, 0xF_0000));
    assert_eq!(d::f::OTG0_OTG_H_TIMING_CNTL__OTG_H_TIMING_DIV_MODE_CURR, Field::new(16, 0x3_0000));
    assert_eq!(d::f::OTG_PIXEL_RATE_DIV__DPDTO0_INT, Field::new(1, 0x1E));
    assert_eq!(d::f::HUBP0_DCHUBP_CNTL__HUBP_VTG_SEL, Field::new(4, 0xF0));
}

#[test]
fn the_cards_bases_place_them_where_the_trace_saw_them() {
    // init.txt 2372 (OTG0_OTG_CONTROL 0x5003 = 0x34C0 + 0x1b43), 2549 (MPCC0_MPCC_OPP_ID 0x9002), 3068 (HPO 0x9e44).
    assert_eq!(d::OTG0_OTG_CONTROL.dword(bases()), Some(0x5003));
    assert_eq!(d::OTG0_OTG_CONTROL.bar5_byte(bases()), Some(0x5003 * 4));
    assert_eq!(d::MPCC0_MPCC_OPP_ID.dword(bases()), Some(0x9002));
    assert_eq!(d::HPO_TOP_HW_CONTROL.dword(bases()), Some(0x9e44));
    assert_eq!(d::OTG_PIXEL_RATE_DIV.dword(bases()), Some(0xC0 + 0x6f));
    // A table without the base gives no address, never a guess.
    assert_eq!(d::MPCC0_MPCC_OPP_ID.dword(&bases()[..3]), None);
}

/// Inside BAR5 lies everything but the display's audio controller (HDA): 115 registers on base 3 from offset
/// 0x4b7000 on, which BitsOS's display code never names.
#[test]
fn only_the_audio_controller_lies_past_bar5() {
    let count = |i: u8| d::REGS.iter().filter(|r| r.base_idx == i).count();
    assert_eq!((count(0), count(1), count(2), count(3), count(4), d::REGS.len()), (89, 115, 5315, 1561, 0, 7080));
    let past: Vec<&Reg> = d::REGS.iter().filter(|r| r.bar5_byte(bases()).is_none()).collect();
    assert_eq!(past.len(), 115);
    let hda = ["AZ", "CORB", "GLOBAL_", "INPUT_", "OUTPUT_", "INTERRUPT", "MAJOR_", "MINOR_", "STATE", "STREAM", "WAKE", "WALL"];
    for r in &past {
        assert!(r.base_idx == 3 && r.offset >= 0x4b_7000, "{} past BAR5 off the audio block", r.name);
        assert!(hda.iter().any(|p| r.name.starts_with(p)), "{} is no audio controller register", r.name);
    }
    assert!(d::REGS.iter().filter(|r| r.offset < 0x4b_7000).all(|r| r.bar5_byte(bases()).is_some()));
}

#[test]
fn names_are_unique_and_found() {
    assert_eq!(BLOCKS.len(), 1);
    assert_eq!(by_name("dcn_4_1_0", "OTG0_OTG_CONTROL"), Some(d::OTG0_OTG_CONTROL));
    assert_eq!(by_name("dcn_4_1_0", "NOPE"), None);
    let mut names: Vec<&str> = d::REGS.iter().map(|r| r.name).collect();
    names.sort_unstable();
    let n = names.len();
    names.dedup();
    assert_eq!(names.len(), n);
    // An index of an index/data pair (`ix`) is no MMIO register and is never placed.
    assert!(by_name("dcn_4_1_0", d::ix::ID2_CNVC_FLOW_CONTROL.name).is_none());
}

/// Four of each pipe's blocks (dcn401_resource.c:706-719), each instance a fixed stride from instance 0, at the
/// trace's dwords; and instance k's fields are instance 0's.
#[test]
fn instances_repeat_with_the_traces_strides() {
    let b = bases();
    let dw = |r: Reg| r.dword(b).unwrap();
    let sets: [([Reg; 4], u32, [u32; 4]); 8] = [
        ([d::OTG0_OTG_CONTROL, d::OTG1_OTG_CONTROL, d::OTG2_OTG_CONTROL, d::OTG3_OTG_CONTROL], 0x80, [0x5003, 0x5083, 0x5103, 0x5183]),
        ([d::ODM0_OPTC_DATA_SOURCE_SELECT, d::ODM1_OPTC_DATA_SOURCE_SELECT, d::ODM2_OPTC_DATA_SOURCE_SELECT, d::ODM3_OPTC_DATA_SOURCE_SELECT], 0x10, [0x4f8b, 0x4f9b, 0x4fab, 0x4fbb]),
        ([d::HUBP0_DCHUBP_CNTL, d::HUBP1_DCHUBP_CNTL, d::HUBP2_DCHUBP_CNTL, d::HUBP3_DCHUBP_CNTL], 0xdc, [0x3ab4, 0x3b90, 0x3c6c, 0x3d48]),
        ([d::HUBPREQ0_DCSURF_FLIP_CONTROL2, d::HUBPREQ1_DCSURF_FLIP_CONTROL2, d::HUBPREQ2_DCSURF_FLIP_CONTROL2, d::HUBPREQ3_DCSURF_FLIP_CONTROL2], 0xdc, [0x3ad4, 0x3bb0, 0x3c8c, 0x3d68]),
        ([d::DPP_TOP0_DPP_CONTROL, d::DPP_TOP1_DPP_CONTROL, d::DPP_TOP2_DPP_CONTROL, d::DPP_TOP3_DPP_CONTROL], 0x16b, [0x4185, 0x42f0, 0x445b, 0x45c6]),
        ([d::DSC_TOP0_DSC_TOP_CONTROL, d::DSC_TOP1_DSC_TOP_CONTROL, d::DSC_TOP2_DSC_TOP_CONTROL, d::DSC_TOP3_DSC_TOP_CONTROL], 0x5c, [0x64c0, 0x651c, 0x6578, 0x65d4]),
        ([d::DIG0_DIG_BE_CLK_CNTL, d::DIG1_DIG_BE_CLK_CNTL, d::DIG2_DIG_BE_CLK_CNTL, d::DIG3_DIG_BE_CLK_CNTL], 0x124, [0x557b, 0x569f, 0x57c3, 0x58e7]),
        ([d::MPCC0_MPCC_OPP_ID, d::MPCC1_MPCC_OPP_ID, d::MPCC2_MPCC_OPP_ID, d::MPCC3_MPCC_OPP_ID], 0x15, [0x9002, 0x9017, 0x902c, 0x9041]),
    ];
    for (regs, stride, seen) in sets {
        for (k, r) in regs.iter().enumerate() {
            assert_eq!(dw(*r), dw(regs[0]) + stride * k as u32, "{}", r.name);
        }
        assert_eq!(regs.map(dw), seen, "{}", regs[0].name);
    }
    use d::f;
    for (a, b) in [
        (f::OTG0_OTG_CONTROL__OTG_OUT_MUX, f::OTG3_OTG_CONTROL__OTG_OUT_MUX),
        (f::OTG0_OTG_H_TIMING_CNTL__OTG_H_TIMING_DIV_MODE_CURR, f::OTG2_OTG_H_TIMING_CNTL__OTG_H_TIMING_DIV_MODE_CURR),
        (f::HUBP0_DCHUBP_CNTL__HUBP_VTG_SEL, f::HUBP3_DCHUBP_CNTL__HUBP_VTG_SEL),
        (f::ODM0_OPTC_DATA_SOURCE_SELECT__OPTC_NUM_OF_INPUT_SEGMENT, f::ODM1_OPTC_DATA_SOURCE_SELECT__OPTC_NUM_OF_INPUT_SEGMENT),
        (f::DIG0_DIG_BE_CLK_CNTL__DIG_BE_MODE, f::DIG2_DIG_BE_CLK_CNTL__DIG_BE_MODE),
    ] {
        assert_eq!(a, b);
    }
}

/// (name, dword) of every access line of a linuxseq fixture (`R`, `W`, `WAIT`), unnamed dwords left out.
fn trace_lines(fixture: &str) -> Vec<(String, u32)> {
    let mut out = Vec::new();
    for l in fixture.lines().filter(|l| !l.starts_with('#')) {
        let t: Vec<&str> = l.split_whitespace().collect();
        let Some(i) = t.iter().position(|k| matches!(*k, "R" | "W" | "WAIT")) else { continue };
        let (Some(name), Some(dw)) = (t.get(i + 1), t.get(i + 2)) else { continue };
        if name.starts_with("UNNAMED_") {
            continue;
        }
        let dw = u32::from_str_radix(dw.trim_start_matches("0x"), 16).unwrap_or_else(|e| panic!("{l}: {e}"));
        out.push((String::from(*name), dw));
    }
    out
}

/// Every DCN name in Linux's trace of the card has the generated register at the trace's dword: the decoder
/// (host/gaming-pc/gx-trace-decode.py) and this crate read the same header, so nothing here is copied by hand.
#[test]
fn every_dcn_name_of_the_trace_lies_where_the_trace_saw_it() {
    let b = bases();
    for (fixture, text, names) in [
        ("display.txt", include_str!("../../drivers/amdgpu/src/rdna4/linuxseq/display.txt"), Some(344)),
        ("dcn/lit.txt", include_str!("../../drivers/amdgpu/src/rdna4/linuxseq/dcn/lit.txt"), None),
        ("dcn/flip.txt", include_str!("../../drivers/amdgpu/src/rdna4/linuxseq/dcn/flip.txt"), None),
    ] {
        let lines = trace_lines(text);
        let mut seen: BTreeMap<String, u32> = BTreeMap::new();
        for (name, dw) in &lines {
            match by_name("dcn_4_1_0", name) {
                Some(r) => {
                    assert_eq!(r.dword(b), Some(*dw), "{fixture}: {name}");
                    seen.insert(name.clone(), *dw);
                }
                // The display section holds the other blocks Linux touches meanwhile (the display clocks' SMU
                // mailbox, a TLB flush, the BIOS scratch and the MM index); the other two fixtures hold none.
                None => assert!(names.is_some() && ["MP1_SMN_C2PMSG_", "MMVM_", "BIF_BX"].iter().any(|p| name.starts_with(p)), "{fixture}: {name} is in no DCN header"),
            }
        }
        assert!(!seen.is_empty(), "{fixture}");
        if let Some(n) = names {
            assert_eq!(seen.len(), n, "{fixture}");
        }
    }
}

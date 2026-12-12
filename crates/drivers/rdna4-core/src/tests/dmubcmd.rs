use crate::dmubcmd::*;

/// The header's bit layout as `struct dmub_cmd_header` declares it (dmub_cmd.h:2070-2079), each field on its own.
#[test]
fn the_header_fields_lie_where_dmub_cmd_h_puts_them() {
    let one = |h: Header| h.word();
    let zero = Header { kind: 0, sub_type: 0, ret_status: false, multi_cmd_pending: false, is_reg_based: false, payload_bytes: 0 };
    assert_eq!(one(Header { kind: 0xff, ..zero }), 0xff);
    assert_eq!(one(Header { sub_type: 0xff, ..zero }), 0xff00);
    assert_eq!(one(Header { ret_status: true, ..zero }), 1 << 16);
    assert_eq!(one(Header { multi_cmd_pending: true, ..zero }), 1 << 17);
    assert_eq!(one(Header { is_reg_based: true, ..zero }), 1 << 18);
    assert_eq!(one(Header { payload_bytes: 0x3f, ..zero }), 0x3f << 24);
    let (back, reserved) = Header::of(0xffff_ffff);
    assert_eq!(reserved, 0x1f << 19 | 0b11 << 30, "reserved0 is bits 19-23, reserved1 bits 30-31");
    assert_eq!(back.word(), 0xffff_ffff & !reserved);
}

#[test]
fn the_cab_entries_are_linuxs_bytes() {
    let fit = cab(Cab::FitInCab, 4);
    assert_eq!(&fit[..6], &[75, 2, 0, 2, 4, 0], "type 75, sub type 2, payload_bytes 2 in byte 3, ways, debug bits");
    assert!(fit[6..].iter().all(|b| *b == 0));
    assert_eq!(&cab(Cab::NoIdleOptimization, 9)[..6], &[75, 0, 0, 2, 0, 0], "only FIT_IN_CAB carries the ways");
    assert_eq!(&cab(Cab::NotFitInCab, 9)[..6], &[75, 3, 0, 2, 0, 0]);
    assert_eq!(CAB_PAYLOAD, 2, "sizeof(dmub_rb_cmd_cab_for_ss) 6 under pack(1) less the 4-byte header");
}

#[test]
fn the_verdict_lets_through_only_linuxs_cab_commands() {
    assert_eq!(verdict(&cab(Cab::NoIdleOptimization, 0)), Verdict::Allowed(Sent::NoIdle));
    assert_eq!(verdict(&cab(Cab::NotFitInCab, 0)), Verdict::Allowed(Sent::NotFit));
    for w in 1..=16 {
        assert_eq!(verdict(&cab(Cab::FitInCab, w)), Verdict::Allowed(Sent::Fit(w)));
    }
    assert!(matches!(verdict(&cab(Cab::FitInCab, 17)), Verdict::Never(_)), "more ways than the cache has");
    assert!(matches!(verdict(&cab(Cab::FitInCab, 0)), Verdict::Never(_)), "no ways for a plane that scans");
    assert!(matches!(verdict(&cab(Cab::NoDcnReq, 0)), Verdict::Never(_)), "a plane scans");
    let mut odd = cab(Cab::FitInCab, 4);
    odd[5] = 1;
    assert!(matches!(verdict(&odd), Verdict::Never(_)), "debug bits");
    let mut tail = cab(Cab::NoIdleOptimization, 0);
    tail[63] = 1;
    assert!(matches!(verdict(&tail), Verdict::Never(_)), "a byte past the payload");
    let mut chained = cab(Cab::NoIdleOptimization, 0);
    chained[2] = 0x02;
    assert!(matches!(verdict(&chained), Verdict::Never(_)), "multi_cmd_pending");
    let mut ways_on_disallow = cab(Cab::NoIdleOptimization, 0);
    ways_on_disallow[4] = 4;
    assert!(matches!(verdict(&ways_on_disallow), Verdict::Never(_)));
    for (kind, never) in [(6u8, true), (72, true), (76, true), (64, true), (83, true), (91, true), (69, true), (0, false), (74, false), (92, false)] {
        let mut e = [0u8; RB_CMD_SIZE];
        e[0] = kind;
        e[3] = 2;
        let v = verdict(&e);
        assert_eq!(matches!(v, Verdict::Never(_)), never, "{kind}: {v:?}");
        assert!(!matches!(v, Verdict::Allowed(_)), "{kind}");
    }
}

#[test]
fn the_gpint_word_is_the_stream_mask() {
    assert_eq!(gpint(GPINT_STREAM_MASK, 0xf), 0x1008_000f, "the trace's first mask word (load line 25247)");
    assert_eq!(gpint(GPINT_STREAM_MASK, 0x3), 0x1008_0003, "the trace's second (load line 26217)");
    assert_eq!(gpint_acked(0x1008_000f), 0x0008_000f, "the trace's answer");
    assert!(gpint_verdict(gpint(GPINT_STREAM_MASK, 1), 1).is_ok());
    assert!(gpint_verdict(gpint(GPINT_STREAM_MASK, 3), 1).is_err(), "a pipe that is not lit");
    assert!(gpint_verdict(gpint(7, 1), 1).is_err(), "another GPINT command");
}

/// The trace's PMFW answered GetNumUmcChannels with 16 (load line 2298); GC 12.0.1 is ASICREV 0x50 + rev_id.
#[test]
fn the_mall_is_64_mib_on_this_card() {
    assert_eq!(mall_channels(16, 0x51), 16);
    assert_eq!(mall_channels(16, 0x50), 16);
    assert_eq!(max_cab_bytes(16, 0x51), 64 << 20);
    assert_eq!(mall_channels(16, 0x41), 8, "GC 12.0.0's clamp");
    assert_eq!(mall_channels(12, 0x51), 8, "a power of two");
    assert_eq!(mall_channels(1, 0x51), 0, "never odd");
    assert_eq!(mall_channels(64, 0x51), 16);
}

#[test]
fn the_firmwares_picture_takes_four_ways() {
    let bytes = linear_mall_bytes(2560, 1440, 4).unwrap();
    assert_eq!(bytes, 2560 * 1440 * 4);
    assert_eq!(linear_mall_bytes(2561, 1, 4), Some(2624 * 4), "the width up to the 64-pixel macro tile");
    let max = max_cab_bytes(16, 0x51);
    assert_eq!(mall_ways(bytes, max), 4, "230402 lines over 65536 a way");
    assert_eq!(mall_ways(0, max), 0);
    assert_eq!(mall_ways(1, 0), u32::MAX);
    assert_eq!(mall_ways(max, max), 17, "two lines more than the whole cache");
    assert_eq!(&allow_for(4)[..6], &[75, 2, 0, 2, 4, 0]);
    assert_eq!(&allow_for(17)[..6], &[75, 3, 0, 2, 0, 0]);
    assert_eq!(&allow_for(u32::MAX)[..6], &[75, 3, 0, 2, 0, 0]);
}

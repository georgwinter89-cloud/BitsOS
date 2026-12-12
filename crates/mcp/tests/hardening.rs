//! MC hardening (A1): text answers above 4 MB are cut with a note instead of lost, and the caller goes on (the
//! cut is mcp-wire's, on bitsmcp's side of the gate, as for every remote call). The socket half of A1 (a trickled
//! head or body gets no more than its time from the first byte, a client that never reads its answer holds no one
//! up) is bitsmcp's since wave 65: its tests `trickled_heads_and_bodies_get_408` and
//! `a_client_that_never_reads_holds_no_one_up` (user/services/bitsmcp/tests/wire.rs).
mod common;
use common::*;

#[test]
fn text_above_4_mb_is_cut_not_lost() {
    let srv = serve(|_| {});
    let mut c = Caller::new(&srv);
    for (unit, n) in [("x", 5_000_000), ("\u{1}", 1_000_000), ("ä", 4_400_000)] {
        c.write(tool_call(1, "t_text", &format!(r#"{{"bytes":{n},"unit":"{}"}}"#, unit.chars().map(|ch| format!("\\u{:04x}", ch as u32)).collect::<String>())));
        let a = c.answer(30_000).expect("an answer");
        let t = texts(&a);
        assert!(!is_error(&a) && a.body.len() <= mcp::rpc::ANSWER_MAX, "{unit:?}: {} bytes", a.body.len());
        assert!(t.starts_with(&unit.repeat(1000)) && t.contains("[... cut: the last "), "{unit:?}");
        assert_eq!(a.status, 200, "the caller goes on");
    }
    stop(srv);
}

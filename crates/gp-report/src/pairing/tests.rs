use super::*;
use alloc::string::ToString;
use alloc::vec;
use mcp_wire::der::element;

/// A certificate's shape with `n` as its serial (the shape is what the kernel checks; `der`'s own tests hold it
/// to bitsmcp's rule).
fn shaped(n: u8) -> Vec<u8> {
    let tbs = element(0x30, &[&element(0x02, &[&[n]])]);
    let alg = element(0x30, &[&element(0x06, &[&[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]])]);
    element(0x30, &[&tbs, &alg, &element(0x03, &[&[0, 1, 2, 3]])])
}

fn hash(d: &[u8]) -> String {
    alloc::format!("hash-of-{}", d.len())
}

/// Only a missing server.crt is "not made"; any other read error is unread with its words (never "not made"); a
/// cut certificate is read again while it changes and is incomplete once the same bytes come twice; a whole one
/// is made with its hash.
#[test]
fn the_key_is_made_only_from_a_whole_certificate_and_an_error_stays_an_error() {
    let c = shaped(1);
    assert_eq!(key_step(Err(ReadError::Missing), None, &hash), KeyStep::Done(ServerKey::NotMade));
    let eio = ReadError::Failed("Lesefehler EIO".to_string());
    assert_eq!(key_step(Err(eio.clone()), None, &hash), KeyStep::Done(ServerKey::Unread("Lesefehler EIO".to_string())));
    assert_eq!(key_step(Err(eio), Some(&c[..5]), &hash), KeyStep::Done(ServerKey::Unread("Lesefehler EIO".to_string())));
    let cut = &c[..c.len() - 3];
    assert_eq!(key_step(Ok(cut), None, &hash), KeyStep::Again, "the first read of a cut file");
    assert_eq!(key_step(Ok(cut), Some(&c[..4]), &hash), KeyStep::Again, "it grew since the read before");
    assert_eq!(key_step(Ok(cut), Some(cut), &hash), KeyStep::Done(ServerKey::Incomplete), "it stopped growing");
    assert_eq!(key_step(Ok(&[]), Some(&[]), &hash), KeyStep::Done(ServerKey::Incomplete), "an empty file that stays empty");
    assert_eq!(key_step(Ok(&c), Some(cut), &hash), KeyStep::Done(ServerKey::Made(hash(&c))));
    assert_eq!(key_step(Ok(&c), None, &hash), KeyStep::Done(ServerKey::Made(hash(&c))));
}

/// The folder missing is "no desk yet" with the volume's writability; a folder or file read error is unread with
/// its words; the files count by bitsmcp's rule (the service's own certificate and junk never count).
#[test]
fn the_paired_folder_says_unread_on_an_error_and_counts_by_bitsmcps_rule() {
    let (server, desk, other) = (shaped(1), shaped(2), shaped(3));
    assert_eq!(paired(Err(ReadError::Missing), Some(&server), true), Pairing::NotYet { writable: true });
    assert_eq!(paired(Err(ReadError::Missing), None, false), Pairing::NotYet { writable: false });
    assert_eq!(paired(Err(ReadError::Failed("Lesefehler EIO".to_string())), Some(&server), true), Pairing::Unread("Lesefehler EIO".to_string()));
    let one_bad = vec![Ok(desk.clone()), Err("Lesefehler EIO".to_string())];
    assert_eq!(paired(Ok(one_bad), Some(&server), true), Pairing::Unread("Lesefehler EIO".to_string()));
    assert_eq!(paired(Ok(vec![]), Some(&server), false), Pairing::NotYet { writable: false });
    let half = vec![Ok(vec![0x30, 0x82, 0x01]), Ok(server.clone()), Ok(b"no certificate".to_vec())];
    assert_eq!(paired(Ok(half), Some(&server), true), Pairing::NotYet { writable: true });
    assert_eq!(paired(Ok(vec![Ok(desk.clone()), Ok(desk.clone())]), Some(&server), true), Pairing::Paired(1));
    assert_eq!(paired(Ok(vec![Ok(desk), Ok(other)]), None, true), Pairing::Paired(2));
}

/// Only non-empty `.der` files up to the cap are read: the empty first.der bitsmcp keeps open, another name or a
/// file past `CERT_MAX` are not.
#[test]
fn only_der_files_within_the_cap_are_read() {
    assert!(is_candidate(b"first.der", 300));
    assert!(is_candidate(b"DESK.DER", der::CERT_MAX as u64));
    assert!(!is_candidate(b"first.der", 0));
    assert!(!is_candidate(b"first.der", der::CERT_MAX as u64 + 1));
    assert!(!is_candidate(b"first.bad", 300));
    assert!(!is_candidate(b"server.crt", 300));
}

const NONE: &str = "Gekoppelt: noch kein Rechner";
const ONE: &str = "Gekoppelt: ja, mit einem Rechner";

/// W65-4: the page's follow-up after a question shows each new pairing row and ends only after reads that say nothing new.
#[test]
fn the_follow_up_shows_each_new_row_and_ends_on_quiet_reads() {
    let mut f = Follow::new(NONE.to_string());
    assert_eq!(f.read(NONE), FollowStep::Again, "bitsmcp has not written the key yet");
    assert_eq!(f.read(ONE), FollowStep::Show);
    for i in 1..FOLLOW_QUIET {
        assert_eq!(f.read(ONE), FollowStep::Again, "quiet read {i}");
    }
    assert_eq!(f.read(ONE), FollowStep::Done, "the last quiet read ends it");
    let mut g = Follow::new("a".to_string());
    for _ in 1..FOLLOW_QUIET {
        assert_eq!(g.read("a"), FollowStep::Again);
    }
    assert_eq!(g.read("b"), FollowStep::Show, "a change on the last read before the end still shows");
    assert_eq!(g.read("c"), FollowStep::Show, "and every new row after it");
    assert_eq!(g.read("c"), FollowStep::Again, "the quiet count starts again after a new row");
}

/// W65-4: a question that changed nothing (refused, given up) ends the follow-up after the quiet reads, the row unchanged.
#[test]
fn a_refused_question_ends_the_follow_up_without_a_change() {
    let mut f = Follow::new(NONE.to_string());
    let steps: Vec<FollowStep> = (0..FOLLOW_QUIET).map(|_| f.read(NONE)).collect();
    assert!(!steps.contains(&FollowStep::Show), "{steps:?}");
    assert_eq!(steps.last(), Some(&FollowStep::Done));
}

fn made() -> ServerKey {
    ServerKey::Made("ab".repeat(32))
}

fn eio() -> String {
    "Lesefehler 5".to_string()
}

/// The reader's reads merged in, then the row the follow-up gets: the kernel's `reader` and `Back::look` in order.
fn follow_reads(held: &mut (Pairing, ServerKey), f: &mut Follow, reads: &[(Pairing, ServerKey)]) -> Vec<FollowStep> {
    reads
        .iter()
        .map(|r| {
            merge(held, r.clone());
            f.read(&crate::rows::pairing(&held.0, &held.1))
        })
        .collect()
}

/// W65-4: a stick whose reads fail now and then: rows that come and go are shown once at most, the follow-up ends
/// within a bound, and a read error never replaces the pairing a read knew (page and file keep "ja").
#[test]
fn rows_that_come_and_go_end_the_follow_up_and_an_error_never_replaces_ja() {
    let mut held = (Pairing::NotYet { writable: true }, made());
    let mut f = Follow::new(crate::rows::pairing(&held.0, &held.1));
    let flaky = [(Pairing::Paired(1), made()), (Pairing::Unread(eio()), ServerKey::Unread(eio()))];
    let reads: Vec<_> = (0..40).map(|i| flaky[i % 2].clone()).collect();
    let steps = follow_reads(&mut held, &mut f, &reads);
    let end = steps.iter().position(|s| *s == FollowStep::Done).expect("the follow-up ends");
    assert!(end < 1 + FOLLOW_QUIET as usize, "ended after {end} reads: {steps:?}");
    assert_eq!(steps.iter().filter(|s| **s == FollowStep::Show).count(), 1, "only ja is shown: {steps:?}");
    assert_eq!(steps[0], FollowStep::Show);
    assert_eq!(held, (Pairing::Paired(1), made()), "the held row ends on ja after the error reads");

    let mut g = Follow::new(NONE.to_string());
    let rows = [ONE, NONE, "Gekoppelt: ja, mit 2 Rechnern"];
    let steps: Vec<FollowStep> = (0..40).map(|i| g.read(rows[i % 3])).collect();
    let shown = steps.iter().filter(|s| **s == FollowStep::Show).count();
    assert_eq!(shown, 2, "each new known row once, a row held before is no news: {steps:?}");
    assert!(steps.contains(&FollowStep::Done), "known rows that come and go end it too: {steps:?}");
}

/// W65-4: while the reader holds only a row that knew nothing, a read error is still news, and a known row after
/// it too; a later error never replaces the known row.
#[test]
fn an_unknown_row_is_replaced_by_a_new_error_and_by_a_known_row() {
    let mut held = (Pairing::Reading, ServerKey::Reading);
    let mut f = Follow::new(crate::rows::pairing(&held.0, &held.1));
    let failed = (Pairing::Unread(eio()), ServerKey::Unread(eio()));
    let steps = follow_reads(&mut held, &mut f, &[failed.clone(), (Pairing::Paired(1), made()), failed]);
    assert_eq!(steps, [FollowStep::Show, FollowStep::Show, FollowStep::Again], "but never over the known row");
    assert_eq!(held, (Pairing::Paired(1), made()));
}

/// W65-4: each part (the paired folder, the service's key) a read knew replaces the held one on its own; a part it
/// did not know replaces only a part not known either, and the read says it kept one.
#[test]
fn each_part_a_read_knew_replaces_the_held_one_and_an_unknown_part_only_an_unknown_one() {
    for p in [Pairing::NoVolume, Pairing::Reading, Pairing::Unread(eio())] {
        let mut held = (Pairing::Paired(1), made());
        assert!(merge(&mut held, (p.clone(), made())), "{p:?} is kept out");
        assert_eq!(held, (Pairing::Paired(1), made()), "{p:?}");
    }
    for k in [ServerKey::Reading, ServerKey::Unread(eio())] {
        let mut held = (Pairing::NotYet { writable: false }, ServerKey::NotMade);
        assert!(merge(&mut held, (Pairing::NotYet { writable: false }, k.clone())), "{k:?} is kept out");
        assert_eq!(held, (Pairing::NotYet { writable: false }, ServerKey::NotMade), "{k:?}");
    }
    let mut held = (Pairing::NotYet { writable: true }, ServerKey::Incomplete);
    assert!(!merge(&mut held, (Pairing::Paired(2), made())), "a known read keeps nothing");
    assert_eq!(held, (Pairing::Paired(2), made()));
    let mut held = (Pairing::NoVolume, ServerKey::Reading);
    assert!(!merge(&mut held, (Pairing::Unread(eio()), ServerKey::Unread(eio()))), "unknown over unknown keeps nothing");
    assert_eq!(held, (Pairing::Unread(eio()), ServerKey::Unread(eio())));
}

/// W65-4: a collection after a known row (the 60-s one, or a card's address) whose read knew nothing keeps the
/// known row: every collection's row is the reader's held row.
#[test]
fn a_known_row_stays_when_a_later_read_knew_nothing() {
    let mut held = (Pairing::Reading, ServerKey::Reading);
    merge(&mut held, (Pairing::Paired(1), made()));
    let ja = crate::rows::pairing(&held.0, &held.1);
    for bad in [(Pairing::Unread(eio()), ServerKey::Unread(eio())), (Pairing::NoVolume, ServerKey::Reading)] {
        assert!(merge(&mut held, bad));
        assert_eq!(crate::rows::pairing(&held.0, &held.1), ja);
    }
}

/// W65-4: a pairing read beside a key that failed is news after "noch kein Rechner" (the key part keeps what was
/// read before).
#[test]
fn a_pairing_read_beside_a_failed_key_is_shown() {
    let mut held = (Pairing::NotYet { writable: true }, made());
    let mut f = Follow::new(crate::rows::pairing(&held.0, &held.1));
    let steps = follow_reads(&mut held, &mut f, &[(Pairing::Paired(1), ServerKey::Unread(eio()))]);
    assert_eq!(steps, [FollowStep::Show]);
    assert_eq!(held, (Pairing::Paired(1), made()));
}

/// W65-4: a key that is never readable, from the page's first row ("hat noch nicht geantwortet") on, is shown with
/// its failure mark; nothing known hides it.
#[test]
fn a_key_never_readable_is_shown_over_the_first_unknown_row() {
    let mut held = (Pairing::Reading, ServerKey::Reading);
    let mut f = Follow::new(crate::rows::pairing(&held.0, &held.1));
    let read = (Pairing::NotYet { writable: true }, ServerKey::Unread(eio()));
    let steps = follow_reads(&mut held, &mut f, &[read.clone(), read]);
    assert_eq!(steps, [FollowStep::Show, FollowStep::Again]);
    let row = crate::rows::pairing(&held.0, &held.1);
    assert!(row.contains("Bitte fotografieren"), "{row}");
}

/// W65-4: a fresh read that does not come keeps the follow-up only while the page is there; once it ended for good the follow-up ends.
#[test]
fn a_read_that_does_not_come_ends_the_follow_up_once_the_page_is_gone() {
    let mut f = Follow::new(NONE.to_string());
    for _ in 0..3 * FOLLOW_QUIET {
        assert_eq!(f.unread(true), FollowStep::Again, "the page is there: the follow-up waits for the read");
    }
    assert_eq!(f.unread(false), FollowStep::Done, "the page ended: no read, no follow-up");
    assert_eq!(f.read(ONE), FollowStep::Show, "waiting counted no read as quiet");
}

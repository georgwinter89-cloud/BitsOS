use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use super::*;
use crate::files_wire::{Frames, ToDesk, frame};

/// A dialog's answer behind bytes bitscomp has not read yet: the link is full, so a plain flush leaves the answer
/// in the outbox (what the process used to end with).
fn full_link() -> (UnixStream, UnixStream, Out, usize) {
    let (proc_end, desk_end) = UnixStream::pair().unwrap();
    proc_end.set_nonblocking(true).unwrap();
    let mut filled = 0;
    let chunk = vec![0u8; 64 * 1024];
    loop {
        match (&proc_end).write(&chunk) {
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => panic!("filling the link: {e}"),
        }
    }
    let mut out = Out::default();
    out.push(frame(&ToDesk::Answer(crate::files_dialog::Answer { id: 7, chosen: None })));
    out.flush(&mut &proc_end).unwrap();
    assert!(out.pending(), "the answer must wait behind the full link, or this test proves nothing");
    (proc_end, desk_end, out, filled)
}

/// The answer reaches bitscomp once it reads, also when it starts reading only after the process began to end.
#[test]
fn the_answer_behind_a_full_link_reaches_bitscomp() {
    let (proc_end, mut desk_end, mut out, filled) = full_link();
    let reader = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        let mut all = Vec::new();
        desk_end.read_to_end(&mut all).unwrap();
        all
    });
    drain(&mut out, &proc_end, STALL).unwrap();
    assert!(!out.pending());
    drop(proc_end);
    let all = reader.join().unwrap();
    assert!(all.len() > filled, "nothing came after the filler");
    let mut frames = Frames::default();
    frames.fill(&mut &all[filled..]).unwrap();
    match frames.next::<ToDesk>() {
        Some(Ok(ToDesk::Answer(a))) => assert_eq!(a.id, 7),
        other => panic!("bitscomp got {other:?} instead of the answer"),
    }
}

/// A bitscomp that takes nothing does not keep the process: the rest is given up after the stall, and it says so.
#[test]
fn a_link_nobody_reads_is_given_up_after_the_stall() {
    let (proc_end, _desk_end, mut out, _) = full_link();
    let e = drain(&mut out, &proc_end, Duration::from_millis(100)).unwrap_err();
    assert!(e.contains("took none for 100 ms"), "{e}");
}

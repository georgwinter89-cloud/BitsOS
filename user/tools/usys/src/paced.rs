//! The deadlines of a root service's connection (RV-11): a client may rest between its requests as long as the
//! service allows (`idle`), but a request it began must be whole within [`LINE_WAIT`], and an answer it does not
//! read is given up after [`WRITE_WAIT`]. A socket's read timeout alone restarts with every byte, so a client that
//! sends one byte every few seconds would hold its thread for ever; [`Paced`] counts from the request's first byte.
//! No count of connections: as many as come (RV-11), each ends at its deadline. Shared by bitsaccess and bitspkgd
//! (settingsd's own deadlines are its lane's); the line itself is read with settingsd's `read_line`.

use std::io::{BufReader, Error, ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// How long a request may take from its first byte to its end (`uapi::mc::LINE_WAIT_NS`, the kernel's local door
/// keeps the same).
pub const LINE_WAIT: Duration = Duration::from_nanos(uapi::mc::LINE_WAIT_NS);
/// How long an answer may wait for a client that does not read it: bitspkgd's (B4) since its first build.
pub const WRITE_WAIT: Duration = Duration::from_secs(30);

/// The reading half of a connection with its two deadlines; wrap it in a `BufReader` and call [`start_line`]
/// before each request line.
pub struct Paced {
    s: UnixStream,
    idle: Duration,
    /// When the request being read began (its first byte), None while the client rests between requests.
    begun: Option<Instant>,
}

impl Paced {
    /// `s` with `idle` between requests and [`WRITE_WAIT`] for every write on the same socket.
    pub fn new(s: UnixStream, idle: Duration) -> std::io::Result<Paced> {
        s.set_write_timeout(Some(WRITE_WAIT))?;
        Ok(Paced { s, idle, begun: None })
    }
}

/// A new request line is read next from `rd`. When its first bytes already arrived with the last one (the
/// buffer is not empty), its time runs from now; else from its first byte.
pub fn start_line(rd: &mut BufReader<Paced>) {
    let buffered = !rd.buffer().is_empty();
    rd.get_mut().begun = buffered.then(Instant::now);
}

impl Read for Paced {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let wait = match self.begun {
            None => self.idle,
            Some(t) => LINE_WAIT.checked_sub(t.elapsed()).filter(|d| !d.is_zero()).ok_or_else(|| Error::new(ErrorKind::TimedOut, "the request was not whole in time"))?,
        };
        self.s.set_read_timeout(Some(wait))?;
        let n = self.s.read(buf)?;
        if n > 0 && self.begun.is_none() {
            self.begun = Some(Instant::now());
        }
        Ok(n)
    }
}

/// Whether a read ended at one of the deadlines (the socket's timeout says WouldBlock, [`Paced`]'s own TimedOut).
pub fn deadline(e: &Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, Write};

    fn line(rd: &mut BufReader<Paced>) -> std::io::Result<String> {
        start_line(rd);
        let mut l = String::new();
        rd.read_line(&mut l)?;
        Ok(l)
    }

    /// A client that rests is closed after `idle`; one that trickles a request byte by byte (each byte well
    /// inside `idle`) is closed `LINE_WAIT` after its first byte, not after the last. Here the first bytes of the
    /// trickled line came with the line before, so its time runs from then, not from the next byte 4 s later.
    /// Judges time: the close comes within 2 s after the deadline (the reader's wakeup on a loaded host).
    #[test]
    fn a_trickle_ends_at_the_line_deadline() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut rd = BufReader::new(Paced::new(a, Duration::from_millis(300)).unwrap());
        let t = Instant::now();
        assert!(line(&mut rd).is_err_and(|e| deadline(&e)));
        let rested = t.elapsed();
        assert!(rested >= Duration::from_millis(300) && rested < LINE_WAIT, "{rested:?}");

        let (a, mut b2) = UnixStream::pair().unwrap();
        let mut rd = BufReader::new(Paced::new(a, Duration::from_secs(5)).unwrap());
        b2.write_all(b"{\"op\":1}\n{\"op\"").unwrap();
        assert_eq!(line(&mut rd).unwrap(), "{\"op\":1}\n");
        let t = Instant::now();
        let feeder = std::thread::spawn(move || {
            // The next byte after 4 s, then one every second: inside the 5 s idle each time, for longer than
            // LINE_WAIT in all.
            for i in 0..(LINE_WAIT.as_secs() + 3) {
                std::thread::sleep(Duration::from_secs(if i == 0 { 4 } else { 1 }));
                if b2.write_all(b" ").is_err() {
                    return;
                }
            }
        });
        let r = line(&mut rd);
        let took = t.elapsed();
        assert!(r.is_err_and(|e| deadline(&e)), "the trickle was read as a line");
        assert!(took >= LINE_WAIT - Duration::from_millis(50) && took < LINE_WAIT + Duration::from_secs(2), "{took:?}");
        drop(rd);
        feeder.join().unwrap();
        drop(b);
    }

    /// A request that comes whole is read however long the client rested before it (inside `idle`); a client
    /// that never reads its answers blocks the writer only `WRITE_WAIT`.
    #[test]
    fn whole_lines_pass_and_writes_have_a_deadline() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let mut rd = BufReader::new(Paced::new(a.try_clone().unwrap(), Duration::from_secs(5)).unwrap());
        let w = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            b.write_all(b"one\ntwo\n").unwrap();
            b
        });
        assert_eq!(line(&mut rd).unwrap(), "one\n");
        assert_eq!(line(&mut rd).unwrap(), "two\n");
        let _b = w.join().unwrap();
        assert_eq!(a.write_timeout().unwrap(), Some(WRITE_WAIT));
    }
}

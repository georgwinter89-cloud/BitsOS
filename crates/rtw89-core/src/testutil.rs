//! What the hostile-chip tests share: a seeded xorshift64 stream and the garbage a hostile chip answers with.

/// Marsaglia's xorshift64: the same stream from the same non-zero `state`.
pub(crate) fn xorshift64(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// The xorshift64 stream from `seed` as a closure.
pub(crate) fn stream(seed: u64) -> impl FnMut() -> u64 {
    let mut s = seed | 1;
    move || xorshift64(&mut s)
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Src {
    Const(u32),
    Rand,
    /// the chip model, one access in `n` faulty
    Flaky(u64),
}

/// A hostile chip's answers from `src`.
pub(crate) struct Noise {
    pub(crate) src: Src,
    rng: u64,
}

impl Noise {
    pub(crate) fn new(src: Src, seed: u64) -> Noise {
        Noise { src, rng: seed | 1 }
    }
    /// Whether this access goes wrong (always on the all-garbage chips)
    pub(crate) fn fault(&mut self) -> bool {
        match self.src {
            Src::Flaky(n) => xorshift64(&mut self.rng).is_multiple_of(n),
            _ => true,
        }
    }
    /// A garbage value
    pub(crate) fn garbage(&mut self) -> u32 {
        match self.src {
            Src::Const(v) => v,
            _ => (xorshift64(&mut self.rng) >> 16) as u32,
        }
    }
}

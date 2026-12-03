//! xorshift64*, copied from the terminal crate's typing workload (the stream
//! crate cannot depend on it): small, fast, and the same sequence on every machine.

#[derive(Debug, Clone)]
pub struct XorShift(u64);

impl XorShift {
    /// A zero seed would stick at zero, so it is replaced with a fixed one.
    pub fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A value in `0..n` (`n > 0`).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
}

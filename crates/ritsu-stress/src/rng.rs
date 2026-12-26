//! A small deterministic generator, so that a seed means the same everywhere.

/// SplitMix64. Not suitable for anything but tests.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// A value below `end`, which must be positive.
    pub fn below(&mut self, end: usize) -> usize {
        assert!(end > 0);
        (self.next_u64() % end as u64) as usize
    }
    /// A value from `low` to `high`, both included.
    pub fn range(&mut self, low: usize, high: usize) -> usize {
        low + self.below(high - low + 1)
    }
    /// True in about `percent` of 100 calls.
    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    /// An independent generator for another task or thread.
    pub fn fork(&mut self) -> Self {
        Self(self.next_u64())
    }
}

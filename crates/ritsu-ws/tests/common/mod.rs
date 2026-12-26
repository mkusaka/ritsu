//! Shared helpers. Not every test binary uses all of them.
#![allow(dead_code)]

/// Deterministic xorshift generator, so failures reproduce from a seed.
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 16
    }
    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }
    pub fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }
    pub fn text(&mut self, chars: usize) -> String {
        const SET: [char; 8] = [
            'a',
            'z',
            '\u{0}',
            '\u{7f}',
            '\u{e9}',
            '\u{800}',
            '\u{20ac}',
            '\u{1f600}',
        ];
        (0..chars).map(|_| SET[self.below(SET.len())]).collect()
    }
}

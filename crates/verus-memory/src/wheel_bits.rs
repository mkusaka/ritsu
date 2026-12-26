macro_rules! wheel_bits {
    ($emit:ident) => {
        $emit! {
            fn take_low(bits: u64) -> (usize, u64) {
                (bits.trailing_zeros() as usize, bits & (bits - 1))
            }
            fn take_range(occupied: &mut u64, lo: usize, hi: usize) -> u64 {
                let bits = mask(*occupied, lo, hi);
                *occupied ^= bits;
                bits
            }
            fn mark(bits: u64, bit: usize, live: bool) -> u64 {
                if live { bits | (1u64 << bit) } else { bits & !(1u64 << bit) }
            }
        }
    };
}

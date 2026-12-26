// Keep lanes below the stolen ticket and slide only the suffix.
// The top byte is the count and must never enter the ticket lanes.
macro_rules! splice_steps {
    ($emit:ident) => {
        $emit! {
            fn steal_word(word: u64, b: [u8; 8], oldest: bool) -> (u64, Option<u8>) {
                let selected = if oldest { oldest_movable(b) } else { victim(b) };
                match selected {
                    None => (word, None),
                    Some(i) => {
                        let lower = (1u64 << (i * 8)) - 1;
                        let next = (word & lower) | ((word >> 8) & 0x0000_ffff_ffff_ffff & !lower);
                        (next | (((word >> 56) - 1) << 56), Some(b[i]))
                    }
                }
            }
        }
    };
}

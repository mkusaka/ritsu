// A plain FIFO uses all eight ticket bits. Reconstitute the high bit
// through the shared insertion step. The caller reads byte zero from
// the winning pre-state, including the high bit, on a successful pop.
macro_rules! word_steps {
    ($emit:ident) => {
        $emit! {
            fn send_byte(word: u64, ticket: u8) -> u64 {
                push_word(word, ticket & 127, ticket >= 128).0
            }
            fn receive_byte(word: u64) -> u64 {
                pop_word(word).0
            }
            fn close_word(word: u64) -> u64 {
                word | (1u64 << 59)
            }
        }
    };
}

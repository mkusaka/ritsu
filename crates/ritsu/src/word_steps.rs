macro_rules! word_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn word_location(shard: usize) -> (usize, u8) {
                (shard / 8, (shard % 8) as u8)
            }
        }
    };
}

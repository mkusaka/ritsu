macro_rules! word_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn slot_region(id: usize) -> usize {
                id / 56
            }
            fn word_location(shard: usize) -> (usize, u8) {
                (shard / 8, (shard % 8) as u8)
            }
        }
    };
}

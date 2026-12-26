// Shared by the scheduler and the Verus routing harness.
macro_rules! ticket_route {
    ($wrapper:ident) => {
        $wrapper! {
            fn locate(id: usize) -> (usize, u8) {
                (id / 7, (id % 7) as u8)
            }
            fn restore(shard: usize, byte: u8) -> usize {
                shard * 7 + byte as usize
            }
            fn advance(shard: usize, count: usize) -> usize {
                if shard + 1 == count { 0 } else { shard + 1 }
            }
        }
    };
}

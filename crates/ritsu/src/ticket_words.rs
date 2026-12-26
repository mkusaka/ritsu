// Eight independently closed atomic FIFOs share one allocation. Escaped
// wakers retain only their own block, never the entire executor.
include!("word_steps.rs");
macro_rules! word_items { ($($i:item)*) => { $($i)* }; }
word_steps!(word_items);
type Block = [tickets::Word; 8];

struct Words {
    blocks: Box<[Arc<Block>]>,
    count: usize,
}
impl Words {
    fn new(count: usize) -> Self {
        let blocks = (0..count.div_ceil(8))
            .map(|_| Arc::new(Block::default()))
            .collect();
        Self { blocks, count }
    }
    fn route(&self, shard: usize) -> (Arc<Block>, u8) {
        debug_assert!(shard < self.count);
        let (block, index) = word_location(shard);
        (self.blocks[block].clone(), index)
    }
    fn get(&self, shard: usize) -> &tickets::Word {
        debug_assert!(shard < self.count);
        let (block, index) = word_location(shard);
        &self.blocks[block][index as usize]
    }
    fn close(&self) {
        for shard in 0..self.count {
            self.get(shard).close();
        }
    }
}

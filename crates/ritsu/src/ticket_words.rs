// Eight independently closed atomic FIFOs share one allocation. Escaped
// wakers retain only their own block, never the entire executor.
include!("word_steps.rs");
macro_rules! word_items { ($($i:item)*) => { $($i)* }; }
word_steps!(word_items);
type Block = [tickets::Word; 8];

// The owner counts live and quarantined slots. Remote wakers share
// only the word array and cannot change this count.
struct Region {
    words: Arc<Block>,
    occupied: usize,
}
struct Words {
    blocks: Box<[Region]>,
    count: usize,
}
impl Words {
    fn new(count: usize) -> Self {
        let blocks = (0..count.div_ceil(8))
            .map(|_| Region {
                words: Arc::new(Block::default()),
                occupied: 0,
            })
            .collect();
        Self { blocks, count }
    }
    fn occupied(&mut self, id: usize) -> &mut usize {
        &mut self.blocks[slot_region(id)].occupied
    }
    fn empty_region(&self, shard: usize) -> bool {
        self.blocks[word_location(shard).0].occupied == 0
    }
    fn route(&self, shard: usize) -> (Arc<Block>, u8) {
        debug_assert!(shard < self.count);
        let (block, index) = word_location(shard);
        (self.blocks[block].words.clone(), index)
    }
    fn get(&self, shard: usize) -> &tickets::Word {
        debug_assert!(shard < self.count);
        let (block, index) = word_location(shard);
        &self.blocks[block].words[index as usize]
    }
    fn close(&self) {
        for shard in 0..self.count {
            self.get(shard).close();
        }
    }
}

// Eight independently closed atomic FIFOs share one allocation. Escaped
// wakers retain only their own block, never the entire executor.
include!("word_steps.rs");
macro_rules! word_items { ($($i:item)*) => { $($i)* }; }
word_steps!(word_items);
struct Block {
    words: [tickets::Word; 8],
    // Position of the first word among all of them, and their shared marks.
    first: usize,
    posted: Arc<Marks>,
}
impl std::ops::Deref for Block {
    type Target = [tickets::Word; 8];
    fn deref(&self) -> &Self::Target {
        &self.words
    }
}
impl Block {
    // After an accepted send and before waking the owner.
    fn mark(&self, offset: u8) {
        self.posted.set(self.first + offset as usize);
    }
}

// The owner counts live and quarantined slots. Remote wakers share
// only the word array and cannot change this count.
struct Region {
    words: Arc<Block>,
    occupied: usize,
}
struct Words {
    // Allocated from the front by grow.
    blocks: Vec<Region>,
    count: usize,
    posted: Arc<Marks>,
}
impl Words {
    fn new(count: usize) -> Self {
        Self {
            blocks: Vec::new(),
            count,
            posted: Arc::new(Marks::new(count.max(1))),
        }
    }
    fn grow(&mut self) {
        let first = self.blocks.len() * 8;
        debug_assert!(first < self.count);
        self.blocks.push(Region {
            words: Arc::new(Block {
                words: Default::default(),
                first,
                posted: self.posted.clone(),
            }),
            occupied: 0,
        });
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
    // The first word from this one on that holds a ticket, wrapping around.
    // Every later ticket leaves a token, so the owner may sleep on None.
    fn posted(&self, mut from: usize) -> Option<usize> {
        loop {
            let shard = self.posted.next(from)?;
            let empty = || self.get(shard).is_empty();
            if !empty() || self.posted.retire(shard, empty) {
                return Some(shard);
            }
            from = shard;
        }
    }
    fn close(&self) {
        for word in self.blocks.iter().flat_map(|block| block.words.iter()) {
            word.close();
        }
    }
}

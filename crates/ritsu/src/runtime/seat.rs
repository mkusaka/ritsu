// Included by the executor and by Loom with its instrumented atomics.
pub(super) struct Lease {
    seats: Arc<AtomicU8>,
    index: u8,
}
impl Lease {
    fn claim(seats: &Arc<AtomicU8>) -> Option<Self> {
        let mut old = seats.load(Ordering::Relaxed);
        while let Some((index, next)) = IndexQueue::reserve_mask(old) {
            match seats.compare_exchange(old, next, Ordering::Acquire, Ordering::Relaxed) {
                Ok(_) => {
                    return Some(Self {
                        seats: seats.clone(),
                        index,
                    })
                }
                Err(actual) => old = actual,
            }
        }
        None
    }
    fn index(&self) -> u8 {
        self.index
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let bit = IndexQueue::release_mask(self.index);
        let old = self.seats.fetch_or(bit, Ordering::Release);
        debug_assert_eq!(old & bit, 0);
    }
}

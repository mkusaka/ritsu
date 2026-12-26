// Shared with Loom. The enclosing module supplies AtomicU8 and Ordering.
const IDLE: u8 = 0;
const QUEUED: u8 = 1;
const RETIRED: u8 = 2;

struct Gate(AtomicU8);
impl Gate {
    fn new() -> Self {
        Self(AtomicU8::new(IDLE))
    }

    // Even a coalesced wake releases prior writes to the owner's swap.
    fn claim(&self) -> bool {
        self.0.fetch_or(QUEUED, Ordering::AcqRel) == IDLE
    }

    // Owner only, after dequeue and before polling a live job.
    fn begin(&self) {
        let previous = self.0.swap(IDLE, Ordering::AcqRel);
        debug_assert_eq!(previous, QUEUED);
    }

    // Sticky retirement. A preexisting claim must drain before reuse.
    fn retire(&self) -> bool {
        self.0.swap(RETIRED, Ordering::AcqRel) == QUEUED
    }
}

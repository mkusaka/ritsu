use crate::hint_steps::{miss_count, probe_again, probe_limit};
macro_rules! hint_items {
    ($($i:item)*) => { $($i)* };
}
include!("occupancy_steps.rs");
occupancy_steps!(hint_items);

#[derive(Default)]
struct Hint {
    occupied: AtomicBool,
    misses: AtomicU16,
}

impl Hint {
    #[inline]
    fn publish(&self, limit: usize, used: usize) {
        if let Some(occupied) = sample_occupancy(limit, used) {
            store_hint(&self.occupied, occupied);
        }
    }

    // Only one-shot backpressure at capacity one can benefit here.
    // A single-thread executor cannot advance its peer inside this
    // poll. Back off after repeated misses and sample again later.
    fn probe(&self, sending: bool) {
        let misses = self.misses.load(Ordering::Relaxed);
        let mut left = hint::spins(probe_limit(misses));
        loop {
            let occupied = load_hint(&self.occupied);
            left = probe_again(left, sending, occupied);
            if left == 0 {
                if sending == occupied {
                    self.misses.store(miss_count(misses), Ordering::Relaxed);
                } else if misses != 0 {
                    self.misses.store(0, Ordering::Relaxed);
                }
                break;
            }
            hint::spin_loop();
        }
    }
}

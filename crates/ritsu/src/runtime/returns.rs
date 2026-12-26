// Also compiled with Loom atomics. Every accepted reservation owns one
// credit. Only the serial inbox holder subtracts returned credits.
#[derive(Default)]
struct Returns {
    pending: AtomicUsize,
    parked_full: AtomicBool,
}
impl Returns {
    fn publish(&self) -> bool {
        self.pending.fetch_add(1, Ordering::Release);
        self.parked_full.swap(false, Ordering::AcqRel)
    }

    fn drain(&self, live: &mut usize) {
        if self.pending.load(Ordering::Acquire) != 0 {
            let count = self.pending.swap(0, Ordering::Acquire);
            apply_returns(live, count);
        }
    }

    // If publish swaps first, our swap acquires its pending increment.
    // If it swaps later, it must notify, or we already found capacity.
    fn can_scan(&self, live: &mut usize, cap: usize) -> bool {
        if *live < cap {
            return true;
        }
        self.parked_full.swap(true, Ordering::AcqRel);
        self.drain(live);
        if *live < cap {
            self.parked_full.store(false, Ordering::Release);
            return true;
        }
        false
    }
}

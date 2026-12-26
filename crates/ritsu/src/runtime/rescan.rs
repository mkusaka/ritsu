// Also compiled by the worker park model with Loom atomics and thread tokens.
struct Rescan {
    requested: AtomicBool,
    owner: Thread,
}

impl Rescan {
    fn publish(&self) {
        self.requested.swap(true, Ordering::AcqRel);
        self.owner.unpark();
    }

    fn take(&self) -> bool {
        self.requested.swap(false, Ordering::Acquire)
    }
}

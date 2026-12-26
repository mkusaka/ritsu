// Also compiled by the worker park model with Loom atomics and thread tokens.
include!("rescan_steps.rs");

struct Rescan {
    requested: AtomicBool,
    owner: Thread,
}

impl Rescan {
    fn publish(&self) {
        request_rescan!(self.requested, self.owner.unpark());
    }

    fn take(&self) -> bool {
        take_rescan!(self.requested)
    }
}

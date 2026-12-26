// Shared with Loom. The enclosing module supplies AtomicU8 and Ordering.
include!("ticket_owner.rs");
macro_rules! gate_items {
    ($($i:item)*) => { $($i)* };
}
gate_steps!(gate_items);
macro_rules! gate_order_constants {
    ($wake:ident, $begin:ident, $retire:ident) => {
        const WAKE_ORDER: Ordering = Ordering::$wake;
        const BEGIN_ORDER: Ordering = Ordering::$begin;
        const RETIRE_ORDER: Ordering = Ordering::$retire;
    };
}
worker_gate_orders!(gate_order_constants);

struct Gate(AtomicU8);
impl Gate {
    fn new() -> Self {
        Self(AtomicU8::new(IDLE))
    }

    // Even a coalesced wake releases prior writes to the owner's swap.
    fn claim(&self) -> bool {
        publish_wake(self.0.fetch_or(QUEUED, WAKE_ORDER))
    }

    // Owner only, after dequeue and before polling a live job.
    fn begin(&self) {
        let previous = self.0.swap(IDLE, BEGIN_ORDER);
        debug_assert_eq!(previous, QUEUED);
    }

    // Sticky retirement. A preexisting claim must drain before reuse.
    fn retire(&self) -> bool {
        quarantine(self.0.swap(RETIRED, RETIRE_ORDER))
    }
}

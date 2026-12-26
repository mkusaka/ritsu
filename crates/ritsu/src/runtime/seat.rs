// Included by the executor and by Loom with its instrumented atomics.
include!("../ticket_route.rs");
include!("lane_steps.rs");
include!("lease_steps.rs");
macro_rules! lease_order_constants {
    ($load:ident,$claim:ident,$miss:ident,$release:ident) => {
        const LEASE_LOAD: Ordering = Ordering::$load;
        const LEASE_CLAIM: Ordering = Ordering::$claim;
        const LEASE_MISS: Ordering = Ordering::$miss;
        const LEASE_RELEASE: Ordering = Ordering::$release;
    };
}
lease_orders!(lease_order_constants);
macro_rules! seat_items { ($($i:item)*) => { $($i)* }; }
ticket_route!(seat_items);
lane_steps!(seat_items);

struct Lane {
    ready: IndexQueue,
    free: AtomicU8,
}
impl Lane {
    fn new(remaining: usize) -> Self {
        Self {
            ready: IndexQueue::new(),
            free: AtomicU8::new(lane_mask(remaining)),
        }
    }
}

// The includer defines Lanes, which dereferences to its lanes, and a
// released hook that runs after each returned bit.
//
// The lease holds metadata only. The flat payload array is owned by
// the inbox, so a queued task cannot form a cycle through its lease.
pub(super) struct Lease {
    lanes: Arc<Lanes>,
    position: usize,
}
impl Lease {
    fn claim(lanes: &Arc<Lanes>, lane: usize) -> Option<Self> {
        let seats = &lanes[lane].free;
        let mut old = seats.load(LEASE_LOAD);
        while let Some((index, next)) = IndexQueue::reserve_mask(old) {
            match seats.compare_exchange(old, next, LEASE_CLAIM, LEASE_MISS) {
                Ok(_) => {
                    return Some(Self {
                        lanes: lanes.clone(),
                        position: restore(lane, index),
                    })
                }
                Err(actual) => old = actual,
            }
        }
        None
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let (lane, index) = locate(self.position);
        let bit = IndexQueue::release_mask(index);
        let old = self.lanes[lane].free.fetch_or(bit, LEASE_RELEASE);
        debug_assert_eq!(old & bit, 0);
        released(&self.lanes);
    }
}

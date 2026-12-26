// Also compiled with Loom atomics. Every accepted reservation owns one
// credit. Only the serial inbox holder subtracts returned credits.
#[derive(Default)]
struct Returns {
    pending: AtomicUsize,
    parked_full: AtomicBool,
}

include!("return_handshake.rs");

impl Returns {
    fn publish(&self) -> bool {
        publish_return!(return_atomic, self)
    }

    fn drain(&self, live: &mut usize) {
        drain_returns!(return_atomic, self, live);
    }

    fn can_scan(&self, live: &mut usize, cap: usize) -> bool {
        scan_returns!(return_atomic, self, live, cap, self.drain(live))
    }
}

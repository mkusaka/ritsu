//! The endpoints, slot and observer must share one allocation.
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, hint::black_box};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn main() {
    println!("payload_bytes,allocations,bytes,frees");
    fn sample<const N: usize>() {
        let r = Region::new(GLOBAL);
        let (tx, rx) = black_box(ritsu::channel::oneshot::channel::<[u8; N]>());
        let first = r.change();
        tx.send([11; N]).unwrap();
        drop(rx);
        let end = r.change();
        println!(
            "{N},{},{},{}",
            first.allocations, first.bytes_allocated, end.deallocations
        );
        assert_eq!(first.allocations, end.deallocations);
        assert_eq!(first.allocations, 1);
    }
    sample::<0>();
    sample::<8>();
    sample::<4096>();
}

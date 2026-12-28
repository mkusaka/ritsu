//! Matched capacity-return scans. This excludes the inbox mutex,
//! waiter dispatch and OS wake. Use separate CPU cores for handoff.
#![forbid(unsafe_code)]
use std::{
    hint::black_box,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Instant,
};

#[allow(dead_code)]
#[path = "../../../crates/verus-async/src/join.rs"]
mod join;
#[allow(dead_code)]
#[path = "../../../crates/verus-async/src/remote.rs"]
mod remote;
use remote::release_live;
macro_rules! last_item {
    ($item:item) => { $item };
    ($item:item $($rest:item)+) => { last_item!($($rest)+); };
}

include!("../../../crates/ritsu/src/runtime/return_steps.rs");
return_steps!(last_item);
include!("../../../crates/ritsu/src/runtime/returns.rs");

fn scan<const OLD: bool>(r: &Returns, live: &mut usize, cap: usize) -> bool {
    if !OLD {
        return r.can_scan(live, cap);
    }
    // Original saturated path. Keep the arithmetic and publication
    // identical to the worker to isolate the gate change.
    if *live < cap {
        return true;
    }
    r.parked_full.swap(true, Ordering::AcqRel);
    r.drain(live);
    if *live < cap {
        r.parked_full.store(false, Ordering::Release);
        return true;
    }
    false
}

fn sample<const OLD: bool>(interval: usize) -> f64 {
    let r = Returns::default();
    let n = if interval == 0 { 50_000 } else { 700_000 };
    let start = Instant::now();
    if interval == 0 {
        let turn = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for i in 0..n {
                    while turn.load(Ordering::Acquire) != 2 * i {
                        std::hint::spin_loop();
                    }
                    black_box(r.publish());
                    turn.store(2 * i + 1, Ordering::Release);
                }
            });
            for i in 0..n {
                while turn.load(Ordering::Acquire) != 2 * i + 1 {
                    std::hint::spin_loop();
                }
                let mut live = 1;
                assert!(scan::<OLD>(&r, &mut live, 1));
                assert_eq!(live, 0);
                turn.store(2 * i + 2, Ordering::Release);
            }
        });
    } else {
        for i in 0..n {
            if i & (interval - 1) == 0 {
                black_box(r.publish());
            }
            let mut live = black_box(1);
            black_box(scan::<OLD>(&r, &mut live, 1));
            black_box(live);
        }
    }
    start.elapsed().as_secs_f64() * 1e9 / n as f64
}

fn main() {
    let intervals: &[usize] = if std::env::args().nth(1).as_deref() == Some("handoff") {
        &[0]
    } else {
        &[1, 8, 64]
    };
    println!("interval,sample,store_ns,worker_ns");
    for &interval in intervals {
        for i in 0..30 {
            let (store, worker) = if i % 2 == 0 {
                (sample::<true>(interval), sample::<false>(interval))
            } else {
                let worker = sample::<false>(interval);
                (sample::<true>(interval), worker)
            };
            if i >= 4 {
                println!("{interval},{i},{store:.4},{worker:.4}");
            }
        }
    }
}

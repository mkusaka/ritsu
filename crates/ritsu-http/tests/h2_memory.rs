//! Count requested heap storage across connections on the fuzz target's shared runtime.
use ritsu_http_replay::scripted_peer::{exercise, runtime};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

#[path = "common/replay.rs"]
mod replay;
#[allow(dead_code)]
#[path = "../../ritsu-check/src/rng.rs"]
mod rng;

struct Counting;
#[global_allocator]
static ALLOC: Counting = Counting;
static BYTES: AtomicUsize = AtomicUsize::new(0);
static OBJECTS: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forward pointers and layouts unchanged; the counters never allocate.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            BYTES.fetch_add(layout.size(), Relaxed);
            OBJECTS.fetch_add(1, Relaxed);
            TOTAL.fetch_add(layout.size(), Relaxed);
        }
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        BYTES.fetch_sub(layout.size(), Relaxed);
        OBJECTS.fetch_sub(1, Relaxed);
    }
}

fn live() -> (usize, usize) {
    // Join can return before the worker releases the last task. Sample on its next turn.
    let rt = runtime();
    use std::sync::atomic::{
        AtomicBool,
        Ordering::{Acquire, Release},
    };
    static READY: AtomicBool = AtomicBool::new(false);
    let sample = rt
        .spawn(async move {
            let counts = (BYTES.load(Relaxed), OBJECTS.load(Relaxed));
            READY.store(true, Release);
            counts
        })
        .unwrap();
    while !READY.swap(false, Acquire) {
        std::thread::yield_now();
    }
    rt.block_on(sample).unwrap()
}

fn check(name: &str, n: usize, run: impl Fn()) {
    run(); // Warm up runtime storage for this workload.
    let start = TOTAL.load(Relaxed);
    let batch = |rounds| {
        for _ in 0..rounds {
            run();
        }
        (live(), TOTAL.load(Relaxed) - start)
    };
    // Even captured test output can grow a buffer between samples.
    let first = batch(1);
    let last = batch(9);
    eprintln!("{name} n={n}: {first:?}; n={}: {last:?}", 10 * n);
    assert_eq!(last.0, first.0, "{name}");
}

#[test]
fn memory_returns_after_connections_end() {
    let cases: &[(&str, &[u8], &str)] = &[
        ("clean", &[22, 0, 0, 1, 15, 3], "confirmed"),
        ("reset", &[22, 0, 1, 0, 4, 0], "peer reset"),
        ("cancel read", &[0, 1, 0], "handlers"),
        ("peer gone", &[22, 0, 1, 0, 15, 0], "peer gone"),
        (
            "protocol error",
            include_bytes!("../../../fuzz/corpus/h2_driver/bad_frame"),
            "errors",
        ),
        (
            "shutdown writing",
            &[22, 11, 0, 0, 0, 17, 15, 3],
            "shutdown blocked",
        ),
        ("hold endpoint", &[22, 0, 4, 1, 15, 3, 15, 4], "held"),
    ];
    eprintln!("Live (bytes, objects) and cumulative requested bytes");
    for &(name, data, event) in cases {
        check(name, 100, || {
            for _ in 0..100 {
                let reached = exercise(data);
                assert!(reached.0.contains_key(event), "{name}: {reached:?}");
            }
        });
    }
    let mut inputs = Vec::new();
    replay::replay("h2_driver", 32, |data| inputs.push(data.to_vec()));
    check("mixed", inputs.len(), || {
        for data in &inputs {
            exercise(data);
        }
    });
}

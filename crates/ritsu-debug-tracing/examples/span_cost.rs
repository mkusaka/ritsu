//! Local release microprobe. Allocation counting is confined to this executable.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    future::{poll_fn, Future},
    hint::black_box,
    pin::pin,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    task::{Context, Poll, Waker},
    time::Instant,
};
use tracing::{level_filters::LevelFilter, trace_span, Instrument};
use tracing_subscriber::prelude::*;

struct Count;
static ALLOCS: AtomicU64 = AtomicU64::new(0);
// SAFETY: Each operation forwards the same pointer/layout contract to System.
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.realloc(ptr, layout, size) }
    }
}
#[global_allocator]
static ALLOCATOR: Count = Count;

fn turns(future: impl Future<Output = ()>) {
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    assert!(future.as_mut().poll(&mut cx).is_pending());
    assert!(future.as_mut().poll(&mut cx).is_ready());
}
fn task() -> impl Future<Output = ()> {
    let mut waiting = true;
    poll_fn(move |_| {
        if black_box(std::mem::take(&mut waiting)) {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
}
fn run(label: &str, traced: bool) -> u64 {
    const N: u64 = 200_000;
    let sample = |n| {
        for id in 0..n {
            if traced {
                turns(task().instrument(trace_span!("query", request = black_box(id))));
            } else {
                turns(task());
            }
        }
    };
    sample(2048);
    let before = ALLOCS.load(Relaxed);
    let start = Instant::now();
    sample(N);
    let ns = start.elapsed().as_nanos() as f64 / N as f64;
    let allocations = ALLOCS.load(Relaxed) - before;
    println!("{label}: {ns:.2} ns/span, {allocations}/{N} allocations across two polls and drop");
    allocations
}
fn main() {
    run("no span", false);
    tracing::subscriber::with_default(
        tracing_subscriber::registry().with(LevelFilter::OFF),
        || run("disabled", true),
    );
    tracing::subscriber::with_default(tracing_subscriber::registry(), || {
        run("enabled registry", true)
    });
    tracing::subscriber::with_default(
        tracing_subscriber::registry().with(ritsu_debug_tracing::Timeline::default()),
        || {
            run("enabled bridge, no recording", true);
            ritsu_debug::start();
            let task = ritsu_debug::Task::spawn();
            let turn = task.poll();
            assert_eq!(run("enabled bridge, active recording", true), 0);
            turn.ready();
        },
    );
}

//! Allocations and bytes of one task. These numbers do not depend on the load.
use ritsu_core_proto::{
    runtime::Builder,
    scope::{Limits, Scope},
    task::{self, Runnable, Schedule},
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
    time::Duration,
};

struct Counting;
thread_local! {
    static COUNT: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static LIVE: Cell<isize> = const { Cell::new(0) };
}
// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = COUNT.try_with(|count| {
            let (calls, bytes) = count.get();
            count.set((calls + 1, bytes + layout.size()));
        });
        let _ = LIVE.try_with(|live| live.set(live.get() + layout.size() as isize));
        // SAFETY: promised by the caller.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        let _ = LIVE.try_with(|live| live.set(live.get() - layout.size() as isize));
        // SAFETY: promised by the caller.
        unsafe { System.dealloc(at, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// As large as the header of the scheduler: a pointer and two small fields.
struct Header(#[allow(dead_code)] [usize; 2]);
impl Schedule for Header {
    fn schedule(task: Runnable<Self>) {
        TURN.set(Some(task));
    }
}

#[test]
fn spawn_and_join_costs() {
    let before = COUNT.get();
    let (task, mut handle) = task::new(async { 7usize }, Header([0; 2]));
    let mut context = Context::from_waker(Waker::noop());
    assert!(Pin::new(&mut handle).poll(&mut context).is_pending());
    assert!(task.run().is_none());
    let Poll::Ready(Ok(7)) = Pin::new(&mut handle).poll(&mut context) else {
        panic!("not finished")
    };
    drop(handle);
    let (calls, bytes) = (COUNT.get().0 - before.0, COUNT.get().1 - before.1);
    println!("{calls} allocations, {bytes} bytes");
    assert_eq!(calls, 1);
    assert!(bytes <= 128, "{bytes} bytes");
}

/// A future that keeps `N` bytes across its await and hands its waker out.
async fn holds<const N: usize>(waker: std::sync::Arc<std::sync::Mutex<Option<Waker>>>) {
    let bytes = std::hint::black_box([1u8; N]);
    std::future::poll_fn(|context| {
        let mut slot = waker.lock().unwrap();
        match slot.is_some() {
            true => Poll::Ready(()),
            false => {
                *slot = Some(context.waker().clone());
                Poll::Pending
            }
        }
    })
    .await;
    std::hint::black_box(&bytes);
}

// Bytes that one waker, or an abort handle in place of it, keeps after the end of its task.
fn retained<const N: usize>(by_abort_handle: bool) -> isize {
    let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
    drop(slot.lock());
    let before = LIVE.get();
    let (task, handle) = task::new(holds::<N>(slot.clone()), Header([0; 2]));
    let abort = by_abort_handle.then(|| handle.abort_handle());
    handle.detach();
    // The first turn waits, and the second one ends the task.
    assert!(task.run().is_none());
    TURN.take()
        .unwrap_or_else(|| {
            slot.lock().unwrap().as_ref().unwrap().wake_by_ref();
            TURN.take().unwrap()
        })
        .run();
    if abort.is_some() {
        drop(slot.lock().unwrap().take());
    }
    let kept = LIVE.get() - before;
    drop(slot.lock().unwrap().take());
    drop(abort);
    assert_eq!(LIVE.get(), before, "the last one frees the task");
    kept
}

thread_local! {
    static TURN: Cell<Option<Runnable<Header>>> = const { Cell::new(None) };
}

#[test]
fn a_stale_waker_or_abort_handle_keeps_little() {
    for by_abort_handle in [false, true] {
        let sizes = [
            retained::<16>(by_abort_handle),
            retained::<1024>(by_abort_handle),
            retained::<1900>(by_abort_handle),
            retained::<16384>(by_abort_handle),
        ];
        println!("kept for futures of 16, 1024, 1900 and 16384 bytes: {sizes:?}, by an abort handle: {by_abort_handle}");
        // The limit in the documentation of `AbortHandle`.
        assert!(sizes.iter().all(|&kept| kept > 0 && kept <= 2_150));
    }
}

// One timer for each, and it goes with the scope. The clock could not show that, because a
// worker that sleeps already keeps the time at which it wants to wake up.
#[test]
fn a_scope_that_is_gone_takes_its_timer_along() {
    let runtime = Builder::new(1).build().unwrap();
    let limits = Limits {
        time: Some(Duration::from_secs(3_600)),
        ..Limits::default()
    };
    let kept = |count: usize| {
        let before = LIVE.get();
        for _ in 0..count {
            drop(Scope::new(runtime.spawner(), limits));
        }
        LIVE.get() - before
    };
    // The first one can leave an empty store behind.
    kept(1);
    assert_eq!(kept(1_000), 0);
    let before = COUNT.get().0;
    drop(Scope::new(runtime.spawner(), Limits::default()));
    let free = COUNT.get().0 - before;
    let before = COUNT.get().0;
    drop(Scope::new(runtime.spawner(), limits));
    println!(
        "allocations of a scope: {free}, with a time limit {}",
        COUNT.get().0 - before
    );
}

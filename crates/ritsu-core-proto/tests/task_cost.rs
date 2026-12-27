//! Allocations and bytes of one task. These numbers do not depend on the load.
use ritsu_core_proto::task::{self, Runnable, Schedule};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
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
    // The standard library of macOS allocates each mutex when it is first locked.
    let guarded = cfg!(any(feature = "checked-cells", feature = "held-guards"));
    let mutexes = if !guarded || cfg!(target_os = "linux") {
        0
    } else {
        2
    };
    assert_eq!(
        calls - mutexes,
        1 + usize::from(cfg!(feature = "boxed-futures"))
    );
    if mutexes == 0 {
        assert!(bytes <= 128, "{bytes} bytes");
    }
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

// Bytes that one waker keeps after the end of its task.
fn retained<const N: usize>() -> isize {
    let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
    drop(slot.lock());
    let before = LIVE.get();
    let (task, handle) = task::new(holds::<N>(slot.clone()), Header([0; 2]));
    handle.detach();
    // The first turn waits, and the second one ends the task.
    assert!(task.run().is_none());
    TURN.take()
        .unwrap_or_else(|| {
            slot.lock().unwrap().as_ref().unwrap().wake_by_ref();
            TURN.take().unwrap()
        })
        .run();
    let kept = LIVE.get() - before;
    drop(slot.lock().unwrap().take());
    assert_eq!(LIVE.get(), before, "the last waker frees the task");
    kept
}

thread_local! {
    static TURN: Cell<Option<Runnable<Header>>> = const { Cell::new(None) };
}

#[test]
fn a_stale_waker_keeps_little() {
    let sizes = [retained::<16>(), retained::<1024>(), retained::<16384>()];
    println!("bytes kept by a stale waker for futures of 16, 1024 and 16384 bytes: {sizes:?}");
    assert!(sizes.iter().all(|&kept| kept < task::LARGE as isize + 256));
}

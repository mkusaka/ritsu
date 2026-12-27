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
}
// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = COUNT.try_with(|count| {
            let (calls, bytes) = count.get();
            count.set((calls + 1, bytes + layout.size()));
        });
        // SAFETY: promised by the caller.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        // SAFETY: promised by the caller.
        unsafe { System.dealloc(at, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// As large as the header of the scheduler: a pointer and two small fields.
struct Header(#[allow(dead_code)] [usize; 2]);
impl Schedule for Header {
    fn schedule(_: Runnable<Self>) {}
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
    let mutexes = if !cfg!(feature = "checked-cells") || cfg!(target_os = "linux") {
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

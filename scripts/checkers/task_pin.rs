//! Check the real Arc task's projection and in-place drop for one small !Unpin
//! future, two polls, one retained wake and no other owner or panicking callback.
#![allow(dead_code)]

// Use the original cross-crate types and pure operations, without linking a driver.
extern crate self as verus_async;
extern crate self as verus_memory;
#[path = "../../crates/verus-async/src/completion_queue.rs"]
mod completion_queue;
#[path = "../../crates/ritsu/src/runtime/ready.rs"]
mod ready;
#[path = "../../crates/verus-memory/src/storage.rs"]
mod storage;
#[path = "../../crates/verus-async/src/waiter.rs"]
mod waiter;
use storage::Key;
use task::discard;

#[path = "../../crates/ritsu/src/runtime/join_error.rs"]
mod join_error;
#[path = "../../crates/ritsu-core-proto/src/state.rs"]
mod state;
#[path = "../../crates/ritsu/src/sys/native.rs"]
mod sys;
#[path = "../../crates/ritsu-core-proto/src/task.rs"]
mod task;

struct Cancelled;
mod base {
    pub(crate) use crate::join_error::JoinError as Panic;
    pub(crate) fn panicked(_: Box<dyn std::any::Any + Send>) -> Panic {
        panic!("unwind outside this sequential check")
    }
}

use std::{
    future::Future,
    marker::PhantomPinned,
    panic::UnwindSafe,
    pin::Pin,
    sync::{
        atomic::{AtomicPtr, AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
};

// Kani cannot enter catch_unwind. Run the very same closure; any panic still
// fails verification rather than being recovered. Unwind behavior is out of scope.
fn normal_return<F: FnOnce() -> R + UnwindSafe, R>(f: F) -> std::thread::Result<R> {
    Ok(f())
}

struct Probe {
    polled_at: AtomicPtr<Probe>,
    drops: Arc<AtomicUsize>,
    value: u8,
    _pinned: PhantomPinned,
}

impl Future for Probe {
    type Output = u8;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<u8> {
        let this = self.as_ref().get_ref();
        let at = std::ptr::from_ref(this).cast_mut();
        let old = this.polled_at.load(Relaxed);
        if old.is_null() {
            this.polled_at.store(at, Relaxed);
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            assert_eq!(at, old, "task stays pinned across polls");
            Poll::Ready(this.value)
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        assert_eq!(
            std::ptr::from_ref(self).cast_mut(),
            self.polled_at.load(Relaxed),
            "task destroyed at its pinned address"
        );
        self.drops.fetch_add(1, Relaxed);
    }
}

struct Scheduler;
impl task::Schedule for Scheduler {
    fn schedule(_: task::Runnable<Self>) {
        panic!("the only wake happens during the poll")
    }
}

#[kani::proof]
#[kani::stub(std::panic::catch_unwind, normal_return)]
#[kani::unwind(12)]
fn projected_future_drops_in_place() {
    let drops = Arc::new(AtomicUsize::new(0));
    let (run, handle) = task::new(
        Probe {
            polled_at: AtomicPtr::default(),
            drops: drops.clone(),
            value: kani::any(),
            _pinned: PhantomPinned,
        },
        Scheduler,
    );
    let run = run.run().expect("notified while polling");
    assert_eq!(drops.load(Relaxed), 0);
    assert!(run.run().is_none());
    drop(handle);
    assert_eq!(drops.load(Relaxed), 1);
}

#[derive(Default)]
struct Signal(AtomicUsize);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Relaxed);
    }
}

#[kani::proof]
#[kani::stub(std::panic::catch_unwind, normal_return)]
#[kani::unwind(12)]
fn native_wake_requests() {
    // Two concrete calls, possibly to the same waker target, no hostile callback.
    let first = Arc::new(Signal::default());
    let second = Arc::new(Signal::default());
    let same: bool = kani::any();
    let mut batch = vec![
        Waker::from(first.clone()),
        Waker::from(if same { first.clone() } else { second.clone() }),
    ];
    task::deliver(&mut batch);
    assert!(batch.is_empty());
    assert_eq!(
        first.0.load(Relaxed),
        if same { 2 } else { 1 },
        "one call per wake request"
    );
    assert_eq!(second.0.load(Relaxed), usize::from(!same));
}

#[kani::proof]
#[kani::stub(std::panic::catch_unwind, normal_return)]
#[kani::unwind(20)]
fn child_ready_boundary() {
    // One real Ready queue, one live key and one waiter, with or without
    // cancellation before publication. No scheduling assumptions.
    let ready = ready::Ready::default();
    let mut arena = storage::Arena::new();
    let key = arena.insert(kani::any::<u8>());
    let signal = Arc::new(Signal::default());
    let waker = Waker::from(signal.clone());
    let mut context = Context::from_waker(&waker);
    let mut next = ready.next();
    assert!(Pin::new(&mut next).poll(&mut context).is_pending());
    let cancelled: bool = kani::any();
    if cancelled {
        drop(next);
        ready.push(key);
        assert_eq!(ready.take(), Some(key));
    } else {
        ready.push(key);
        assert_eq!(Pin::new(&mut next).poll(&mut context), Poll::Ready(key));
    }
    assert_eq!(
        signal.0.load(Relaxed),
        usize::from(!cancelled),
        "live child waiter is notified once"
    );
    assert_eq!(ready.take(), None);
}

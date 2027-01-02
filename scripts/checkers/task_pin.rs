//! Native task adapters: pinned slot, wake requests and child-ready queue.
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
#[path = "../../crates/ritsu/src/core/state.rs"]
mod state;
#[path = "../../crates/ritsu/src/sys/native.rs"]
mod sys;
#[path = "../../crates/ritsu/src/core/task.rs"]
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
    panic::{catch_unwind, UnwindSafe},
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
};

// Kani cannot enter catch_unwind. Run the very same closure; any panic still
// fails verification rather than being recovered. Unwind behavior is out of scope.
fn normal_return<F: FnOnce() -> R + UnwindSafe, R>(f: F) -> std::thread::Result<R> {
    Ok(f())
}

#[derive(Default)]
struct Signal(AtomicUsize);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Relaxed);
    }
}

#[kani::proof]
#[kani::stub(catch_unwind, normal_return)]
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
#[kani::stub(catch_unwind, normal_return)]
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

// This sequential harness has no current worker or committed post-poll wait.
mod runtime {
    struct NoWorker;
    impl Drop for NoWorker {
        fn drop(&mut self) {}
    }

    pub(crate) fn begin_poll<H: 'static>(_: &std::task::Waker) -> impl Drop {
        NoWorker
    }
}

// The proof harness supplies these modules at its root.
mod moving_core {
    pub(crate) use crate::*;
}

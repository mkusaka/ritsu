//! Check the real Arc task's projection and in-place drop for one small !Unpin
//! future, two polls, one retained wake and no other owner or panicking callback.
#![allow(dead_code)]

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
    cell::Cell,
    future::Future,
    marker::PhantomPinned,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    task::{Context, Poll},
};

struct Probe {
    polled_at: Cell<usize>,
    drops: Arc<AtomicUsize>,
    value: u8,
    _pinned: PhantomPinned,
}

impl Future for Probe {
    type Output = u8;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<u8> {
        let this = self.as_ref().get_ref();
        let at = std::ptr::from_ref(this).addr();
        if this.polled_at.get() == 0 {
            this.polled_at.set(at);
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            assert_eq!(at, this.polled_at.get(), "task stays pinned across polls");
            Poll::Ready(this.value)
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        assert_eq!(
            std::ptr::from_ref(self).addr(),
            self.polled_at.get(),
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
#[kani::unwind(12)]
fn projected_future_drops_in_place() {
    let drops = Arc::new(AtomicUsize::new(0));
    let (run, handle) = task::new(
        Probe {
            polled_at: Cell::new(0),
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

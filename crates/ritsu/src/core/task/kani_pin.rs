//! Check the native pin and drop adapters while holding one execution right.
use super::{Cells, Stage};
use std::{
    future::Future,
    marker::PhantomPinned,
    pin::Pin,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering::Relaxed},
    task::{Context, Poll, Waker},
};

struct Probe<'a> {
    polled_at: AtomicPtr<Self>,
    drops: &'a AtomicUsize,
    value: u8,
    _pinned: PhantomPinned,
}

impl Future for Probe<'_> {
    type Output = u8;
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<u8> {
        let this = self.as_ref().get_ref();
        let at = std::ptr::from_ref(this).cast_mut();
        let old = this.polled_at.load(Relaxed);
        if old.is_null() {
            this.polled_at.store(at, Relaxed);
            Poll::Pending
        } else {
            assert_eq!(at, old, "task stays pinned across polls");
            Poll::Ready(this.value)
        }
    }
}

impl Drop for Probe<'_> {
    fn drop(&mut self) {
        assert_eq!(
            std::ptr::from_ref(self).cast_mut(),
            self.polled_at.load(Relaxed),
            "task destroyed at its pinned address"
        );
        self.drops.fetch_add(1, Relaxed);
    }
}

#[kani::proof]
#[kani::unwind(8)]
fn projected_future_drops_in_place() {
    // One unmoved slot, one owner, two polls without a handoff or a
    // panicking callback. Arc lifetime and scheduling are outside this cut.
    let drops = AtomicUsize::new(0);
    let value = kani::any();
    let (cells, _token) = Cells::new(
        Stage::<_, u8>::Future(Probe {
            polled_at: AtomicPtr::default(),
            drops: &drops,
            value,
            _pinned: PhantomPinned,
        }),
        None::<Waker>,
    );
    let (mut running, cancel) = cells.begin();
    assert!(!cancel);
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(running.poll_future(&mut cx), Poll::Pending);
    assert_eq!(running.poll_future(&mut cx), Poll::Ready(value));
    assert_eq!(drops.load(Relaxed), 0);
    running.clear_future();
    assert_eq!(drops.load(Relaxed), 1);
}

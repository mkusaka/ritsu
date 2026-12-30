//! Arbitration for a transport that cannot split its directions.
use super::Mutex;
use std::{
    future::poll_fn,
    task::{Context, Poll, Waker},
};

pub(super) struct Home<S> {
    /// Absent while one side uses it.
    pub(super) stream: Option<S>,
    /// The side that was waiting when the stream was last returned.
    pub(super) next: Option<usize>,
    pub(super) waiting: [Option<Waker>; 2],
    /// Woken when another side begins to wait for the stream in use.
    pub(super) holder: Option<Waker>,
    /// Completed reads. A peer that sends has probably received as well.
    pub(super) reads: u64,
    /// A blocked write waiting for the next completed read.
    pub(super) paused: Option<Waker>,
}

pub(super) fn wake(waker: Option<Waker>) {
    if let Some(waker) = waker {
        waker.wake();
    }
}

/// A place in the queue, left on drop.
pub(super) struct Turn<'a, S> {
    pub(super) home: &'a Mutex<Home<S>>,
    pub(super) side: usize,
}

impl<S> Turn<'_, S> {
    pub(super) fn poll(&self, cx: &mut Context<'_>) -> Poll<S> {
        let waker = cx.waker().clone();
        let mut home = self.home.lock().unwrap();
        if home.next.is_none_or(|next| next == self.side) {
            if let Some(stream) = home.stream.take() {
                home.next = None;
                let old = home.waiting[self.side].take();
                drop(home);
                drop(old);
                return Poll::Ready(stream);
            }
        }
        let old = home.waiting[self.side].replace(waker);
        let holder = home.holder.take();
        drop(home);
        drop(old);
        wake(holder);
        Poll::Pending
    }
}

impl<S> Drop for Turn<'_, S> {
    fn drop(&mut self) {
        let mut home = self.home.lock().unwrap();
        let old = home.waiting[self.side].take();
        // Pass on a turn that will not be used.
        let other = (home.next == Some(self.side)).then(|| {
            home.next = None;
            home.waiting[1 - self.side].take()
        });
        drop(home);
        drop(old);
        wake(other.flatten());
    }
}

/// Exclusive use of the stream, which returns home on drop.
pub(super) struct Loan<'a, S> {
    pub(super) home: &'a Mutex<Home<S>>,
    pub(super) side: usize,
    pub(super) stream: Option<S>,
}

impl<S> Drop for Loan<'_, S> {
    fn drop(&mut self) {
        let mut home = self.home.lock().unwrap();
        home.stream = self.stream.take();
        let old = home.holder.take();
        let other = home.waiting[1 - self.side].take();
        home.next = other.is_some().then_some(1 - self.side);
        drop(home);
        drop(old);
        wake(other);
    }
}

/// Wait until a read completes after this many.
pub(super) async fn next_read<S>(home: &Mutex<Home<S>>, seen: u64) {
    poll_fn(|cx| {
        let waker = cx.waker().clone();
        let mut home = home.lock().unwrap();
        if home.reads != seen {
            return Poll::Ready(());
        }
        let old = home.paused.replace(waker);
        drop(home);
        drop(old);
        Poll::Pending
    })
    .await
}

pub(super) fn read_done<S>(home: &Mutex<Home<S>>) {
    let mut home = home.lock().unwrap();
    home.reads = home.reads.wrapping_add(1);
    let paused = home.paused.take();
    drop(home);
    wake(paused);
}

impl<S> Loan<'_, S> {
    /// Wait until the other side waits for the stream.
    pub(super) async fn wanted(home: &Mutex<Home<S>>, side: usize) {
        poll_fn(|cx| {
            let waker = cx.waker().clone();
            let mut home = home.lock().unwrap();
            if home.waiting[1 - side].is_some() {
                return Poll::Ready(());
            }
            let old = home.holder.replace(waker);
            drop(home);
            drop(old);
            Poll::Pending
        })
        .await
    }
}

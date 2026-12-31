//! Arbitration for a transport that cannot split its directions.
use super::Mutex;
#[path = "turn.rs"]
mod turn;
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
        let mut waker = Some(cx.waker().clone());
        let mut home = self.home.lock().unwrap();
        let Home {
            stream,
            next,
            waiting,
            holder,
            ..
        } = &mut *home;
        let (result, old, notify) =
            turn::poll_turn(stream, next, waiting, holder, self.side, &mut waker);
        drop(home);
        drop(old);
        wake(notify);
        result
    }
}

impl<S> Drop for Turn<'_, S> {
    fn drop(&mut self) {
        let mut home = self.home.lock().unwrap();
        let Home { next, waiting, .. } = &mut *home;
        let (old, notify) = turn::leave_turn(next, waiting, self.side);
        drop(home);
        drop(old);
        wake(notify);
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
        let Home {
            stream,
            next,
            waiting,
            holder,
            ..
        } = &mut *home;
        let (prior, old, notify) =
            turn::return_loan(stream, &mut self.stream, next, waiting, holder, self.side);
        drop(home);
        drop(prior);
        drop(old);
        wake(notify);
    }
}

/// Wait until a read completes after this many.
pub(super) async fn next_read<S>(home: &Mutex<Home<S>>, seen: u64) {
    poll_fn(|cx| {
        let waker = cx.waker().clone();
        let mut home = home.lock().unwrap();
        let (done, old) = turn::await_read(home.reads, seen, &mut home.paused, waker);
        drop(home);
        drop(old);
        if done {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await
}

pub(super) fn read_done<S>(home: &Mutex<Home<S>>) {
    let mut home = home.lock().unwrap();
    let Home { reads, paused, .. } = &mut *home;
    let paused = turn::finish_read(reads, paused);
    drop(home);
    wake(paused);
}

impl<S> Loan<'_, S> {
    /// Wait until the other side waits for the stream.
    pub(super) async fn wanted(home: &Mutex<Home<S>>, side: usize) {
        poll_fn(|cx| {
            let waker = cx.waker().clone();
            let mut home = home.lock().unwrap();
            let Home {
                waiting, holder, ..
            } = &mut *home;
            let (wanted, old) = turn::await_peer(waiting, holder, side, waker);
            drop(home);
            drop(old);
            if wanted {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await
    }
}

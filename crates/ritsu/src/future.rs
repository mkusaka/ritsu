//! Structured concurrency for borrowed futures. No child is spawned.
//! Dropping the parent destroys its unfinished children and buffered results.
//! Already submitted I/O may still complete on a driver.
use std::{
    future::{poll_fn, Future},
    num::NonZeroUsize,
    pin::{pin, Pin},
    task::Poll,
};

/// Poll left before right. Drop the losing future before returning.
pub async fn race<T>(left: impl Future<Output = T>, right: impl Future<Output = T>) -> T {
    let (mut left, mut right) = (pin!(left), pin!(right));
    poll_fn(|cx| match left.as_mut().poll(cx) {
        Poll::Pending => right.as_mut().poll(cx),
        done => done,
    })
    .await
}

/// A successful side is never polled again. If both sides fail on the
/// same poll, the left error wins. An error drops the sibling immediately.
pub async fn try_join<A, B, E>(
    left: impl Future<Output = Result<A, E>>,
    right: impl Future<Output = Result<B, E>>,
) -> Result<(A, B), E> {
    let (mut left, mut right) = (pin!(left), pin!(right));
    let (mut a, mut b) = (None, None);
    poll_fn(|cx| {
        if a.is_none() {
            if let Poll::Ready(out) = left.as_mut().poll(cx) {
                a = Some(out?);
            }
        }
        if b.is_none() {
            if let Poll::Ready(out) = right.as_mut().poll(cx) {
                b = Some(out?);
            }
        }
        if a.is_some() && b.is_some() {
            Poll::Ready(Ok((a.take().unwrap(), b.take().unwrap())))
        } else {
            Poll::Pending
        }
    })
    .await
}

/// Poll both futures to completion, returning outputs in argument order.
pub async fn join<A, B>(left: impl Future<Output = A>, right: impl Future<Output = B>) -> (A, B) {
    let Ok(pair) = try_join(
        async { Ok::<_, std::convert::Infallible>(left.await) },
        async { Ok(right.await) },
    )
    .await;
    pair
}

include!("future_steps.rs");
macro_rules! items {($($i:item)*)=>{$($i)*};}
window_steps!(items);

/// Pull at most `limit` active futures from a finite iterator. Admit a
/// replacement whenever a child completes. Return results in input order.
/// Each poll scans the active window. Output storage grows with input size.
pub async fn buffered<I, F>(input: I, limit: NonZeroUsize) -> Vec<F::Output>
where
    I: IntoIterator<Item = F>,
    F: Future,
{
    let mut rest = input.into_iter().fuse();
    let mut active: Vec<(usize, Pin<Box<F>>)> = Vec::new();
    let mut results = Vec::new();
    loop {
        while active.len() < limit.get() {
            let Some(next) = rest.next() else { break };
            let id = results.len();
            results.push(None);
            active.push((id, Box::pin(next)));
        }
        if active.is_empty() {
            break;
        }
        poll_fn(|cx| {
            let mut progress = false;
            let mut i = 0;
            while i < active.len() {
                let (id, future) = &mut active[i];
                match future.as_mut().poll(cx) {
                    Poll::Pending => i += 1,
                    Poll::Ready(value) => {
                        assert!(store_result(&mut results[*id], value));
                        drop(active.swap_remove(i));
                        progress = true;
                    }
                }
            }
            if progress {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        crate::coop::checkpoint().await;
    }
    results.into_iter().map(Option::unwrap).collect()
}

//! A zero-capacity FIFO channel. A match commits both operations under
//! the same lock, even if the waiting peer has not yet been polled again.
//! Dropping an unmatched future withdraws it. Dropping a matched receive
//! discards its private delivery without changing the sender's success.
use super::{RecvError, SendError, TryRecvError, TrySendError};
use crate::primitives::{retire_committed, wake_committed};
use std::{
    collections::BTreeMap,
    future::poll_fn,
    sync::{Arc, Mutex},
    task::{Poll, Waker},
};

include!("../primitives/wait_steps.rs");
include!("rendezvous_steps.rs");
macro_rules! run {
    ($($i:item)*) => { $($i)* };
}
macro_rules! only_next {
    ($first:item $second:item) => {
        $first
    };
}
wait_steps!(only_next);
ticket_map!(run);
rendezvous_steps!(run);

struct State<T> {
    closed: bool,
    next: u128,
    readers: BTreeMap<u128, Waker>,
    writers: BTreeMap<u128, Waker>,
    offers: BTreeMap<u128, T>,
    delivered: BTreeMap<u128, T>,
}
struct Endpoint<T>(Arc<Mutex<State<T>>>);

impl<T> Endpoint<T> {
    fn close(&self, guarded: bool) -> bool {
        let mut state = self.0.lock().unwrap();
        if state.closed {
            return false;
        }
        state.closed = true;
        // Leave unmatched offers available for send errors. Deliveries
        // committed before close are still owned by the matched receiver.
        let readers = detach(&mut state.readers);
        let writers = detach(&mut state.writers);
        drop(state);
        super::close_observers(readers.into_values().chain(writers.into_values()), guarded);
        true
    }
}
impl<T> Drop for Endpoint<T> {
    fn drop(&mut self) {
        self.close(true);
    }
}
/// A cloneable sending endpoint. Dropping the last clone closes the channel.
pub struct Sender<T>(Arc<Endpoint<T>>);
/// A cloneable receiving endpoint. Dropping the last clone closes the channel.
pub struct Receiver<T>(Arc<Endpoint<T>>);
macro_rules! endpoint {
    ($name:ident) => {
        impl<T> Clone for $name<T> {
            fn clone(&self) -> Self {
                Self(self.0.clone())
            }
        }
        impl<T> $name<T> {
            /// Reject further operations and fail those still unmatched. Pairs already
            /// matched complete normally. Returns true only for the call that closed the
            /// channel.
            pub fn close(&self) -> bool {
                self.0.close(false)
            }
            /// Whether new operations are rejected.
            pub fn is_closed(&self) -> bool {
                self.0 .0.lock().unwrap().closed
            }
        }
    };
}
endpoint!(Sender);
endpoint!(Receiver);

/// Create a channel without a buffer. Both sides may be cloned, and dropping
/// the last endpoint of either side closes it.
///
/// ```
/// use ritsu::{channel::rendezvous, future, LocalExecutor};
///
/// let (tx, rx) = rendezvous::channel();
/// // Nobody is waiting yet.
/// assert!(tx.try_send(0).unwrap_err().is_full());
/// LocalExecutor::new().run_until(async {
///     let (sent, received) = future::join(tx.send(7), rx.recv()).await;
///     assert_eq!((sent, received), (Ok(()), Ok(7)));
/// });
/// ```
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let state = Arc::new(Mutex::new(State {
        closed: false,
        next: 0,
        readers: BTreeMap::new(),
        writers: BTreeMap::new(),
        offers: BTreeMap::new(),
        delivered: BTreeMap::new(),
    }));
    (
        Sender(Arc::new(Endpoint(state.clone()))),
        Receiver(Arc::new(Endpoint(state))),
    )
}

struct Registration<'a, T> {
    channel: &'a Mutex<State<T>>,
    ticket: Option<u128>,
    sending: bool,
}
impl<T> Drop for Registration<'_, T> {
    fn drop(&mut self) {
        let Some(id) = self.ticket else { return };
        let mut state = self.channel.lock().unwrap();
        let retired = if self.sending {
            (
                withdraw(&mut state.writers, id),
                withdraw(&mut state.offers, id),
            )
        } else {
            (
                withdraw(&mut state.readers, id),
                withdraw(&mut state.delivered, id),
            )
        };
        drop(state);
        crate::primitives::retire_observer(retired.0);
        drop(retired.1);
    }
}

impl<T> Sender<T> {
    /// Hand the value to a receiver that is already waiting. Otherwise return it
    /// as [`TrySendError::Full`].
    ///
    /// Success means a waiting receiver was matched. The value is dropped if that
    /// receive is cancelled before its next poll.
    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        let mut state = self.0 .0.lock().unwrap();
        if state.closed {
            return Err(TrySendError::Closed(value));
        }
        let State {
            readers, delivered, ..
        } = &mut *state;
        let observer = deliver(readers, delivered, value).map_err(TrySendError::Full)?;
        drop(state);
        wake_committed(observer);
        Ok(())
    }
    /// Wait for a receiver and hand over the value. Fails with the value if the
    /// channel closes before a match.
    ///
    /// Dropping an unmatched send discards the value. Dropping a send after a
    /// receiver took the value does not retract it. Success does not guarantee
    /// that the receive was observed, because it can still be cancelled.
    pub async fn send(&self, value: T) -> Result<(), SendError<T>> {
        crate::coop::checkpoint().await;
        let mut wait = Registration {
            channel: &self.0 .0,
            ticket: None,
            sending: true,
        };
        let mut value = Some(value);
        poll_fn(|cx| {
            let wake = cx.waker().clone();
            let mut state = wait.channel.lock().unwrap();
            let State {
                closed,
                readers,
                delivered,
                writers,
                offers,
                next,
            } = &mut *state;
            if let Some(id) = wait.ticket {
                if !offers.contains_key(&id) {
                    wait.ticket = None;
                    drop(state);
                    retire_committed(Some(wake));
                    return Poll::Ready(Ok(()));
                }
                if *closed {
                    wait.ticket = None;
                    let value = withdraw(offers, id).unwrap();
                    drop(state);
                    retire_committed(Some(wake));
                    return Poll::Ready(Err(SendError(value)));
                }
                let old = refresh(writers, id, wake).unwrap();
                drop(state);
                drop(old);
                return Poll::Pending;
            }
            let value = value.take().unwrap();
            if *closed {
                drop(state);
                retire_committed(Some(wake));
                return Poll::Ready(Err(SendError(value)));
            }
            match deliver(readers, delivered, value) {
                Ok(observer) => {
                    drop(state);
                    wake_committed(observer);
                    retire_committed(Some(wake));
                    Poll::Ready(Ok(()))
                }
                Err(value) => {
                    let id = book(writers, next, wake);
                    wait.ticket = Some(id);
                    deposit(offers, id, value);
                    Poll::Pending
                }
            }
        })
        .await
    }
}

impl<T> Receiver<T> {
    /// Take a value from a sender that is already waiting.
    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        let mut state = self.0 .0.lock().unwrap();
        if state.closed {
            return Err(TryRecvError::Closed);
        }
        let State {
            writers, offers, ..
        } = &mut *state;
        let (observer, value) = accept(writers, offers).ok_or(TryRecvError::Empty)?;
        drop(state);
        wake_committed(observer);
        Ok(value)
    }
    /// Wait for a sender and take its value. Fails if the channel closes before a
    /// match.
    ///
    /// **Not cancellation safe.** Once matched, the value belongs to this future
    /// and the sender has succeeded. Dropping the future before its next poll
    /// drops the value. Avoid racing it against a timeout unless losing a value
    /// is acceptable.
    pub async fn recv(&self) -> Result<T, RecvError> {
        crate::coop::checkpoint().await;
        let mut wait = Registration {
            channel: &self.0 .0,
            ticket: None,
            sending: false,
        };
        poll_fn(|cx| {
            let wake = cx.waker().clone();
            let mut state = wait.channel.lock().unwrap();
            let State {
                closed,
                readers,
                delivered,
                writers,
                offers,
                next,
            } = &mut *state;
            if let Some(id) = wait.ticket {
                if let Some(value) = withdraw(delivered, id) {
                    wait.ticket = None;
                    drop(state);
                    retire_committed(Some(wake));
                    return Poll::Ready(Ok(value));
                }
                if *closed {
                    wait.ticket = None;
                    drop(state);
                    retire_committed(Some(wake));
                    return Poll::Ready(Err(RecvError));
                }
                let old = refresh(readers, id, wake).unwrap();
                drop(state);
                drop(old);
                return Poll::Pending;
            }
            if *closed {
                drop(state);
                retire_committed(Some(wake));
                return Poll::Ready(Err(RecvError));
            }
            if let Some((observer, value)) = accept(writers, offers) {
                drop(state);
                wake_committed(observer);
                retire_committed(Some(wake));
                Poll::Ready(Ok(value))
            } else {
                wait.ticket = Some(book(readers, next, wake));
                Poll::Pending
            }
        })
        .await
    }
}

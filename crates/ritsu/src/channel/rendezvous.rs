//! A FIFO channel without a buffer. The value stays with the sender until a
//! receive returns it, so neither side can lose it by being cancelled.
use super::{fair::FairQueue, RecvError, SendError, TryRecvError};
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
    readers: FairQueue,
    // Every offer belongs to a pending send, which also has a waker here
    // until the offer is taken or the channel closes.
    writers: BTreeMap<u128, Waker>,
    offers: BTreeMap<u128, T>,
}
struct Endpoint<T>(Arc<Mutex<State<T>>>);

impl<T> Endpoint<T> {
    fn close(&self, guarded: bool) -> bool {
        let mut state = self.0.lock().unwrap();
        if state.closed {
            return false;
        }
        state.closed = true;
        // Leave unmatched offers available for send errors.
        let readers = state.readers.batch();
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
            /// Reject further operations and fail those still unmatched. A send whose
            /// value was already taken still succeeds. Returns true only for the call that closed the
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
/// // Nobody is sending yet.
/// assert!(rx.try_recv().is_err());
/// LocalExecutor::new().run_until(async {
///     let (sent, received) = future::join(tx.send(7), rx.recv()).await;
///     assert_eq!((sent, received), (Ok(()), Ok(7)));
/// });
/// ```
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let state = Arc::new(Mutex::new(State {
        closed: false,
        next: 0,
        readers: FairQueue::default(),
        writers: BTreeMap::new(),
        offers: BTreeMap::new(),
    }));
    (
        Sender(Arc::new(Endpoint(state.clone()))),
        Receiver(Arc::new(Endpoint(state))),
    )
}

struct Offer<'a, T> {
    channel: &'a Mutex<State<T>>,
    ticket: Option<u128>,
}
impl<T> Drop for Offer<'_, T> {
    fn drop(&mut self) {
        let Some(id) = self.ticket else { return };
        let mut state = self.channel.lock().unwrap();
        let observer = withdraw(&mut state.writers, id);
        let value = withdraw(&mut state.offers, id);
        drop(state);
        crate::primitives::retire_observer(observer);
        drop(value);
    }
}

struct Request<'a, T> {
    channel: &'a Mutex<State<T>>,
    ticket: Option<u128>,
}
impl<T> Drop for Request<'_, T> {
    fn drop(&mut self) {
        if self.ticket.is_none() {
            return;
        }
        let mut state = self.channel.lock().unwrap();
        // A selected receiver has taken nothing yet. Another one must look.
        let (observer, selected) = state.readers.abandon(&mut self.ticket);
        let next = if selected && !state.offers.is_empty() {
            state.readers.select()
        } else {
            None
        };
        drop(state);
        crate::primitives::retire_observer(observer);
        if let Some(next) = next {
            crate::primitives::wake_selected(next);
        }
    }
}

impl<T> Sender<T> {
    /// Offer the value and wait until a receiver takes it. Fails with the value
    /// if the channel closes first.
    ///
    /// Success means that a receive returned the value. Dropping the future
    /// withdraws the offer and drops the value, unless a receiver already took
    /// it. There is no nonblocking send, because it could not know whether the
    /// value will be taken.
    pub async fn send(&self, value: T) -> Result<(), SendError<T>> {
        crate::coop::checkpoint().await;
        let mut offer = Offer {
            channel: &self.0 .0,
            ticket: None,
        };
        let mut value = Some(value);
        poll_fn(|cx| {
            let wake = cx.waker().clone();
            let mut state = offer.channel.lock().unwrap();
            let State {
                closed,
                readers,
                writers,
                offers,
                next,
            } = &mut *state;
            if let Some(id) = offer.ticket {
                if !offers.contains_key(&id) {
                    offer.ticket = None;
                    drop(state);
                    retire_committed(Some(wake));
                    return Poll::Ready(Ok(()));
                }
                if *closed {
                    offer.ticket = None;
                    let value = withdraw(offers, id).unwrap();
                    drop(state);
                    retire_committed(Some(wake));
                    return Poll::Ready(Err(SendError(value)));
                }
                let old = refresh(writers, id, wake).unwrap();
                drop(state);
                crate::primitives::retire_observer(Some(old));
                return Poll::Pending;
            }
            let value = value.take().unwrap();
            if *closed {
                drop(state);
                retire_committed(Some(wake));
                return Poll::Ready(Err(SendError(value)));
            }
            let id = book(writers, next, wake);
            offer.ticket = Some(id);
            deposit(offers, id, value);
            let reader = readers.select();
            drop(state);
            if let Some(reader) = reader {
                wake_committed(reader);
            }
            Poll::Pending
        })
        .await
    }
}

impl<T> Receiver<T> {
    /// Take the value of the oldest waiting sender without waiting.
    ///
    /// This can overtake a pending [`Receiver::recv`] once. After that a value
    /// is set aside for it and this reports `Empty`.
    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        let mut state = self.0 .0.lock().unwrap();
        if state.closed {
            return Err(TryRecvError::Closed);
        }
        if state.readers.unreserved(state.offers.len()) == 0 {
            return Err(TryRecvError::Empty);
        }
        let State {
            writers, offers, ..
        } = &mut *state;
        let (observer, value) = accept(writers, offers).ok_or(TryRecvError::Empty)?;
        drop(state);
        wake_committed(observer);
        Ok(value)
    }
    /// Wait for a sender and take its value. Fails if the channel closes first.
    ///
    /// Dropping the future before it completes takes nothing. The value stays
    /// with its sender for the next receiver.
    pub async fn recv(&self) -> Result<T, RecvError> {
        crate::coop::checkpoint().await;
        let mut request = Request {
            channel: &self.0 .0,
            ticket: None,
        };
        poll_fn(|cx| {
            let wake = cx.waker().clone();
            let mut state = request.channel.lock().unwrap();
            let State {
                closed,
                readers,
                writers,
                offers,
                ..
            } = &mut *state;
            let turn = readers.poll(&mut request.ticket, wake, offers.len(), *closed);
            let result = if !turn.granted {
                None
            } else if *closed {
                Some(Err(RecvError))
            } else {
                Some(Ok(accept(writers, offers).unwrap()))
            };
            drop(state);
            if let Some(older) = turn.forward {
                wake_committed(older);
            }
            let Some(result) = result else {
                crate::primitives::retire_observer(turn.retired);
                return Poll::Pending;
            };
            retire_committed(turn.retired);
            Poll::Ready(result.map(|(observer, value)| {
                wake_committed(observer);
                value
            }))
        })
        .await
    }
}

//! A FIFO channel without a buffer. The value stays with the sender until a
//! receive returns it, so neither side can lose it by being cancelled.
use super::{fair::FairQueue, RecvError, SendError, TryRecvError};
use crate::primitives::wait_steps::*;
use crate::primitives::{retire_committed, wake_committed};
use crate::sys::sync::Mutex;
use std::{
    collections::BTreeMap,
    future::poll_fn,
    sync::Arc,
    task::{Poll, Waker},
};

#[path = "rendezvous_steps.rs"]
mod rendezvous_steps;
use rendezvous_steps::{accept, deposit};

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
        let mut value = withdraw(&mut state.offers, id);
        drop(state);
        super::abandon_input(observer, None, &mut value);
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
    pub fn send(
        &self,
        value: T,
    ) -> impl std::future::Future<Output = Result<(), SendError<T>>> + '_ {
        self.send_guarded(super::SendInput(Some(value)))
    }

    async fn send_guarded(&self, mut input: super::SendInput<T>) -> Result<(), SendError<T>> {
        crate::coop::checkpoint().await;
        let mut offer = Offer {
            channel: &self.0 .0,
            ticket: None,
        };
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
                // Publishing an offer and acknowledging its outcome are
                // separate turns. Refreshing an unmatched offer is free.
                let accepted = !offers.contains_key(&id);
                if accepted || *closed {
                    if crate::coop::exhausted() {
                        drop(state);
                        retire_committed(Some(wake));
                        return crate::coop::defer(cx);
                    }
                    crate::coop::spend();
                }
                if accepted {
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
            let value = input.take();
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
    ///
    /// Each offer wakes one waiting receiver. If that future is then only kept, neither
    /// polled nor dropped, the value stays from the others. Drop a pending receive, instead
    /// of keeping it across other work.
    pub async fn recv(&self) -> Result<T, RecvError> {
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
            if crate::coop::exhausted() && readers.grantable(request.ticket, offers.len(), *closed)
            {
                drop(state);
                retire_committed(Some(wake));
                return crate::coop::defer(cx);
            }
            let turn = readers.poll(&mut request.ticket, wake, offers.len(), *closed);
            if turn.granted {
                crate::coop::spend();
            }
            let result = if !turn.granted {
                None
            } else if *closed {
                Some(Err(RecvError))
            } else {
                Some(Ok(accept(writers, offers).unwrap()))
            };
            drop(state);
            let Some(result) = result else {
                crate::primitives::retire_observer(turn.retired);
                return Poll::Pending;
            };
            // A clone's destructor can wait for the sender to finish.
            let result = result.map(|(observer, value)| {
                wake_committed(observer);
                value
            });
            retire_committed(turn.retired);
            Poll::Ready(result)
        })
        .await
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use crate::coop;
    use std::{
        future::Future,
        pin::Pin,
        sync::atomic::{AtomicUsize, Ordering},
        task::{Context, Wake},
    };

    #[derive(Default)]
    struct Signal(AtomicUsize);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    fn exhausted<F: Future>(future: Pin<&mut F>, wakes: usize) {
        coop::scoped(|| {
            for _ in 0..coop::DEFAULT_BUDGET {
                coop::spend();
            }
            let signal = Arc::new(Signal::default());
            let waker = Waker::from(signal.clone());
            assert!(future.poll(&mut Context::from_waker(&waker)).is_pending());
            assert_eq!(signal.0.load(Ordering::Relaxed), wakes);
        });
    }

    // Unlike Arc<Wake>, a raw waker may call back on every clone's drop.
    #[allow(unsafe_code)]
    fn blocking_clone(on_drop: impl FnOnce() + 'static) -> Waker {
        use std::task::{RawWaker, RawWakerVTable};
        thread_local! {
            static HOOK: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
        }
        fn raw(_: *const ()) -> RawWaker {
            static OPS: RawWakerVTable = RawWakerVTable::new(
                raw,
                |_| {},
                |_| {},
                |_| {
                    if let Some(hook) = HOOK.take() {
                        hook();
                    }
                },
            );
            RawWaker::new(std::ptr::null(), &OPS)
        }
        HOOK.set(Some(Box::new(on_drop)));
        // SAFETY: static table, no pointer is dereferenced or owned. Each
        // thread can only take its own hook, once. Both wakes are no-ops.
        unsafe { Waker::from_raw(raw(std::ptr::null())) }
    }

    #[test]
    fn send_unlocks_before_retiring_each_unused_clone() {
        let (tx, rx) = channel();
        let check = |send: Pin<&mut dyn Future<Output = Result<(), SendError<i32>>>>| {
            let other = rx.clone();
            let unlocked = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let observed = unlocked.clone();
            let waker = blocking_clone(move || {
                observed.store(other.0 .0.try_lock().is_ok(), Ordering::Relaxed);
            });
            let result = send.poll(&mut Context::from_waker(&waker));
            // Check outside the hook: retirement isolates destructor panics.
            assert!(unlocked.load(Ordering::Relaxed));
            result
        };

        let mut accepted = std::pin::pin!(tx.send(1));
        assert!(poll(accepted.as_mut()).is_pending());
        assert_eq!(rx.try_recv(), Ok(1));
        coop::scoped(|| {
            for _ in 0..coop::DEFAULT_BUDGET {
                coop::spend();
            }
            assert!(check(accepted.as_mut()).is_pending());
        });
        assert_eq!(check(accepted.as_mut()), Poll::Ready(Ok(())));

        let mut offered = std::pin::pin!(tx.send(2));
        assert!(poll(offered.as_mut()).is_pending());
        rx.close();
        assert_eq!(check(offered.as_mut()), Poll::Ready(Err(SendError(2))));
        assert_eq!(
            check(std::pin::pin!(tx.send(3))),
            Poll::Ready(Err(SendError(3)))
        );
    }

    fn retirement(exhaust: bool) {
        use std::{sync::mpsc, time::Duration};
        const LIMIT: Duration = Duration::from_secs(60);
        let (tx, rx) = channel();
        let mut send = std::pin::pin!(tx.send(7));
        let signal = Arc::new(Signal::default());
        let waker = Waker::from(signal.clone());
        assert!(send
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        let (entered, blocked) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let other = rx.clone();
        let worker = std::thread::spawn(move || {
            coop::scoped(|| {
                if exhaust {
                    for _ in 0..coop::DEFAULT_BUDGET {
                        coop::spend();
                    }
                }
                let waker = blocking_clone(move || {
                    entered.send(()).unwrap();
                    gate.recv_timeout(LIMIT).unwrap();
                });
                std::pin::pin!(other.recv()).poll(&mut Context::from_waker(&waker))
            })
        });
        blocked.recv_timeout(LIMIT).unwrap();
        let unlocked = rx.0 .0.try_lock().is_ok();
        let wakes = signal.0.load(Ordering::Relaxed);
        release.send(()).unwrap();
        let result = worker.join().unwrap();
        assert!(unlocked, "receiver retired a clone under the channel lock");
        assert_eq!(wakes, usize::from(!exhaust));
        assert_eq!(
            result,
            if exhaust {
                Poll::Pending
            } else {
                Poll::Ready(Ok(7))
            }
        );
    }

    #[test]
    fn deferred_receive_unlocks_before_retirement() {
        retirement(true);
    }

    #[test]
    fn accepted_send_is_woken_before_retirement() {
        retirement(false);
    }

    #[test]
    fn yield_before_acceptance_and_before_acknowledgement() {
        let (tx, rx) = channel();
        let mut receiver = std::pin::pin!(rx.recv());
        assert!(poll(receiver.as_mut()).is_pending());
        let mut sender = std::pin::pin!(tx.send(7));
        assert!(poll(sender.as_mut()).is_pending());
        exhausted(receiver.as_mut(), 1);
        exhausted(sender.as_mut(), 0);
        assert_eq!(poll(receiver.as_mut()), Poll::Ready(Ok(7)));
        exhausted(sender.as_mut(), 1);
        assert_eq!(poll(sender.as_mut()), Poll::Ready(Ok(())));
    }

    #[test]
    fn a_restored_reader_keeps_the_replacement_across_a_quota_yield() {
        let (tx, rx) = channel();
        let mut first = std::pin::pin!(rx.recv());
        let mut second = std::pin::pin!(rx.recv());
        assert!(poll(first.as_mut()).is_pending());
        assert!(poll(second.as_mut()).is_pending());
        {
            let mut lost = std::pin::pin!(tx.send(3));
            assert!(poll(lost.as_mut()).is_pending());
        }
        exhausted(first.as_mut(), 0);

        let mut replacement = std::pin::pin!(tx.send(7));
        assert!(poll(replacement.as_mut()).is_pending());
        exhausted(first.as_mut(), 1);
        assert!(poll(second.as_mut()).is_pending());
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(poll(first.as_mut()), Poll::Ready(Ok(7)));
        assert_eq!(poll(replacement.as_mut()), Poll::Ready(Ok(())));
        assert!(poll(second.as_mut()).is_pending());
    }

    #[test]
    fn deferred_close_preserves_the_returned_payload() {
        let (tx, rx) = channel();
        let mut sender = std::pin::pin!(tx.send(9));
        assert!(poll(sender.as_mut()).is_pending());
        rx.close();
        exhausted(sender.as_mut(), 1);
        assert_eq!(poll(sender.as_mut()), Poll::Ready(Err(SendError(9))));
    }

    #[test]
    fn cancelling_a_deferred_acceptance_transfers_the_offer() {
        let (tx, rx) = channel();
        let mut sender = std::pin::pin!(tx.send(5));
        let mut successor = std::pin::pin!(rx.recv());
        let signal = Arc::new(Signal::default());
        let waker = Waker::from(signal.clone());
        {
            let mut first = std::pin::pin!(rx.recv());
            exhausted(first.as_mut(), 0);
            let mut cx = Context::from_waker(&waker);
            assert!(successor.as_mut().poll(&mut cx).is_pending());
            assert!(poll(sender.as_mut()).is_pending());
            exhausted(first.as_mut(), 1);
            assert_eq!(signal.0.load(Ordering::Relaxed), 0);
        }
        assert_eq!(signal.0.load(Ordering::Relaxed), 1);
        assert_eq!(poll(successor.as_mut()), Poll::Ready(Ok(5)));
        assert_eq!(poll(sender.as_mut()), Poll::Ready(Ok(())));
    }
}

//! A FIFO oracle with one outstanding call per direction. A selected
//! call that loses a race reserves the next unit until completion or drop.
use proptest::prelude::*;
use ritsu::channel::{self, RecvError, SendError, TryRecvError, TrySendError};
use std::{
    collections::VecDeque,
    future::Future,
    sync::Arc,
    task::{Context, Poll, Waker},
};

#[derive(Default)]
struct Turn {
    waiting: bool,
    selected: bool,
    protected: bool,
}

impl Turn {
    fn supply(&mut self) {
        self.selected |= self.waiting;
    }

    fn miss(&mut self) {
        self.protected |= self.selected;
        self.selected = false;
        self.waiting = true;
    }
}

fn trace(capacity: usize, steps: &[u8], close: usize) {
    let (tx, rx) = channel::bounded(capacity);
    // Hold one test reference to each distinct input. The channel can
    // own an additional reference only in a pending send or in its FIFO.
    let inputs: Vec<_> = (0..steps.len()).map(Arc::new).collect();
    let mut fifo = VecDeque::<usize>::new();
    let mut offer = None;
    let mut receive = None;
    let mut reader = Turn::default();
    let mut writer = Turn::default();
    let mut cx = Context::from_waker(Waker::noop());
    let mut closed = false;
    for (index, op) in steps.iter().copied().enumerate() {
        if index == close {
            assert!(rx.close());
            closed = true;
        }
        match op {
            0 => {
                let expected = if closed {
                    Err(TrySendError::Closed(inputs[index].clone()))
                } else if fifo.len() + usize::from(writer.protected) >= capacity {
                    Err(TrySendError::Full(inputs[index].clone()))
                } else {
                    fifo.push_back(index);
                    reader.supply();
                    Ok(())
                };
                assert_eq!(tx.try_send(inputs[index].clone()), expected);
            }
            1 => {
                let expected = if closed && fifo.is_empty() {
                    Err(TryRecvError::Closed)
                } else if !closed && fifo.len() <= usize::from(reader.protected) {
                    Err(TryRecvError::Empty)
                } else {
                    writer.supply();
                    Ok(inputs[fifo.pop_front().unwrap()].clone())
                };
                assert_eq!(rx.try_recv(), expected);
            }
            2 => {
                let start = || (index, Box::pin(tx.send(inputs[index].clone())));
                let (id, pending) = offer.get_or_insert_with(start);
                let expected = if closed {
                    Poll::Ready(Err(SendError(inputs[*id].clone())))
                } else if fifo.len() < capacity {
                    fifo.push_back(*id);
                    reader.supply();
                    Poll::Ready(Ok(()))
                } else {
                    writer.miss();
                    Poll::Pending
                };
                assert_eq!(pending.as_mut().poll(&mut cx), expected);
                if expected.is_ready() {
                    offer = None;
                    writer = Turn::default();
                }
            }
            3 => {
                let pending = receive.get_or_insert_with(|| Box::pin(rx.recv()));
                let expected = if let Some(value) = fifo.pop_front() {
                    writer.supply();
                    Poll::Ready(Ok(inputs[value].clone()))
                } else if closed {
                    Poll::Ready(Err(RecvError))
                } else {
                    reader.miss();
                    Poll::Pending
                };
                assert_eq!(pending.as_mut().poll(&mut cx), expected);
                if expected.is_ready() {
                    receive = None;
                    reader = Turn::default();
                }
            }
            4 => {
                offer = None;
                writer = Turn::default();
            }
            5 => {
                receive = None;
                reader = Turn::default();
            }
            6 => {
                let start = || (index, Box::pin(tx.send(inputs[index].clone())));
                offer.get_or_insert_with(start);
            }
            _ => {
                receive.get_or_insert_with(|| Box::pin(rx.recv()));
            }
        }
        assert_eq!(rx.len(), fifo.len());
        assert_eq!(tx.is_closed(), closed);
        let private = offer.as_ref().map(|(id, _)| *id);
        for (id, input) in inputs[..=index].iter().enumerate() {
            let live = private == Some(id) || fifo.contains(&id);
            assert_eq!(Arc::strong_count(input), 1 + usize::from(live));
        }
    }
    drop(offer);
    drop(receive);
    assert_eq!(tx.close(), !closed);
    for item in fifo {
        assert!(Arc::ptr_eq(&rx.try_recv().unwrap(), &inputs[item]));
    }
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
    assert!(inputs.iter().all(|item| Arc::strong_count(item) == 1));
}

proptest! {
    #[test]
    fn bounded_fifo_matches_retries(capacity in 1usize..=4, close in 0usize..180,
        steps in prop::collection::vec(0u8..8, 1..160)) {
        trace(capacity, &steps, close);
    }
}

fn once<F: Future>(call: F) -> Poll<F::Output> {
    std::pin::pin!(call).poll(&mut Context::from_waker(Waker::noop()))
}

// Each pending poll is cancelled at the end of the operation. A new
// exclusive borrower must never inherit the previous call's payload.
fn exclusive(
    capacity: usize,
    steps: &[u8],
    mut rx: channel::SingleReceiver<usize>,
    mut send: impl FnMut(usize, bool) -> Poll<Result<(), SendError<usize>>>,
) {
    let mut fifo = VecDeque::new();
    for (id, op) in steps.iter().copied().enumerate() {
        if op <= 1 {
            let expected = if fifo.len() == capacity {
                Poll::Pending
            } else {
                fifo.push_back(id);
                Poll::Ready(Ok(()))
            };
            assert_eq!(send(id, op == 1), expected);
        } else {
            let expected = match fifo.pop_front() {
                Some(v) => Poll::Ready(Ok(v)),
                None => Poll::Pending,
            };
            assert_eq!(once(rx.recv()), expected);
        }
        assert_eq!(rx.len(), fifo.len());
    }
    drop(send);
    assert!(rx.is_closed());
    for id in fifo {
        assert_eq!(once(rx.recv()), Poll::Ready(Ok(id)));
    }
    assert_eq!(once(rx.recv()), Poll::Ready(Err(RecvError)));
}

proptest! {
    #[test]
    fn exclusive_endpoints_drain_after_producer_drop(capacity in 1usize..=4,
        steps in prop::collection::vec(0u8..4, 1..160)) {
        let (mut tx, rx) = channel::spsc::bounded(capacity);
        exclusive(capacity, &steps, rx, move |id, _| once(tx.send(id)));

        let (a, rx) = channel::mpsc::bounded(capacity);
        let b = a.clone();
        exclusive(capacity, &steps, rx, move |id, other| {
            let tx = if other { &b } else { &a };
            once(tx.send(id))
        });
    }
}

#[derive(Clone, Copy)]
enum Offer {
    Private(usize),
    Published(usize),
    Accepted,
}

fn rendezvous(steps: &[(u8, usize)], close: usize) {
    const SENDERS: usize = 4;
    let (tx, rx) = channel::rendezvous::channel();
    let mut calls = [const { None }; SENDERS];
    let mut offered = VecDeque::new();
    let inputs: Vec<_> = (0..steps.len()).map(Arc::new).collect();
    let mut cx = Context::from_waker(Waker::noop());
    for (index, &(op, id)) in steps.iter().enumerate() {
        if index == close {
            assert!(tx.close());
        }
        let closed = index >= close;
        match op {
            0 | 1 => {
                let (state, call) = calls[id].get_or_insert_with(|| {
                    let future = tx.send(inputs[index].clone());
                    (Offer::Private(index), Box::pin(future))
                });
                if op == 0 {
                    continue;
                }
                let expected = match *state {
                    Offer::Accepted => Poll::Ready(Ok(())),
                    Offer::Private(key) | Offer::Published(key) if closed => {
                        offered.retain(|&sender| sender != id);
                        Poll::Ready(Err(SendError(inputs[key].clone())))
                    }
                    Offer::Private(key) => {
                        offered.push_back(id);
                        *state = Offer::Published(key);
                        Poll::Pending
                    }
                    Offer::Published(_) => Poll::Pending,
                };
                assert_eq!(call.as_mut().poll(&mut cx), expected);
                if expected.is_ready() {
                    calls[id] = None;
                }
            }
            2 => {
                offered.retain(|&sender| sender != id);
                calls[id] = None;
            }
            _ => {
                let result = rx.try_recv();
                if closed {
                    assert_eq!(result, Err(TryRecvError::Closed));
                } else if let Some(sender) = offered.pop_front() {
                    let (state, _) = calls[sender].as_mut().unwrap();
                    let Offer::Published(key) = *state else {
                        panic!("receiver took an unpublished offer");
                    };
                    assert!(Arc::ptr_eq(&result.unwrap(), &inputs[key]));
                    *state = Offer::Accepted;
                } else {
                    assert_eq!(result, Err(TryRecvError::Empty));
                }
            }
        }
    }
    drop(calls);
    assert!(inputs.iter().all(|item| Arc::strong_count(item) == 1));
}

proptest! {
    #[test]
    fn rendezvous_withdrawal_preserves_fifo(
        steps in prop::collection::vec((0u8..4, 0usize..4), 1..160), close in 0usize..180
    ) {
        rendezvous(&steps, close);
    }
}

// Keep the complete logical log in the oracle, including evicted values.
// Only the unread, capacity-bounded suffix may have a channel reference.
fn broadcast(capacity: usize, steps: &[(u8, usize, usize)], close: usize) {
    use channel::broadcast::{RecvError as Failure, TryRecvError as ReadError};

    let (tx, first) = channel::broadcast::channel(capacity);
    let mut calls = [Some(first), None, None, None];
    let mut seen = [Some(0usize), None, None, None];
    let mut log = Vec::new();
    for (index, &(op, id, source)) in steps.iter().enumerate() {
        if index == close {
            assert!(tx.close());
        }
        let closed = index >= close;
        match op {
            0 | 1 => {
                let count = seen.iter().flatten().count();
                let input = Arc::new(index);
                let sent = tx.send(input.clone());
                if closed || count == 0 {
                    assert!(Arc::ptr_eq(&sent.unwrap_err().0, &input));
                } else {
                    assert_eq!(sent.unwrap(), count);
                    log.push(input);
                }
            }
            2 => {
                calls[id] = Some(tx.subscribe());
                seen[id] = Some(log.len());
            }
            3 => {
                calls[id] = calls[source].clone();
                seen[id] = seen[source];
            }
            4 => {
                calls[id] = None;
                seen[id] = None;
            }
            _ => {
                if let Some(position) = &mut seen[id] {
                    let rx = calls[id].as_mut().unwrap();
                    let result = if op == 5 {
                        rx.try_recv()
                    } else {
                        match once(rx.recv()) {
                            Poll::Pending => Err(ReadError::Empty),
                            Poll::Ready(Ok(item)) => Ok(item),
                            Poll::Ready(Err(Failure::Closed)) => Err(ReadError::Closed),
                            Poll::Ready(Err(Failure::Lagged(n))) => Err(ReadError::Lagged(n)),
                        }
                    };
                    let oldest = log.len().saturating_sub(capacity);
                    if *position < oldest {
                        let lag = (oldest - *position) as u64;
                        assert_eq!(result.unwrap_err(), ReadError::Lagged(lag));
                        *position = oldest;
                    } else if *position < log.len() {
                        assert!(Arc::ptr_eq(result.unwrap().as_ref(), &log[*position]));
                        *position += 1;
                    } else if closed {
                        assert_eq!(result.unwrap_err(), ReadError::Closed);
                    } else {
                        assert_eq!(result.unwrap_err(), ReadError::Empty);
                    }
                }
            }
        }
        assert_eq!(tx.receiver_count(), seen.iter().flatten().count());
        let first = seen.iter().flatten().copied().min().unwrap_or(log.len());
        let kept = first.max(log.len().saturating_sub(capacity));
        for (i, item) in log.iter().enumerate() {
            assert_eq!(Arc::strong_count(item), 1 + usize::from(i >= kept));
        }
    }
    drop(calls);
    assert!(log.iter().all(|item| Arc::strong_count(item) == 1));
}

proptest! {
    #[test]
    fn broadcast_exact_unread_suffix(
        capacity in 1usize..=4, close in 0usize..180,
        steps in prop::collection::vec((0u8..7, 0usize..4, 0usize..4), 1..160)
    ) {
        broadcast(capacity, &steps, close);
    }
}

// A second oracle deliberately does not track tickets or reservations.
// At a checkpoint, run only the calls whose real observers were signalled.
// Any remaining writer then requires a full FIFO and any remaining reader
// requires an empty one. After close no call may remain asleep.
mod progress {
    use super::*;
    use std::{
        pin::Pin,
        sync::atomic::{AtomicBool, Ordering},
        task::Wake,
    };

    const SLOTS: usize = 8;
    const WRITERS: usize = SLOTS / 2;

    struct Bell(AtomicBool);

    impl Wake for Bell {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    struct Call<'a> {
        future: Pin<Box<dyn Future<Output = Option<usize>> + 'a>>,
        bell: Arc<Bell>,
    }

    struct Model<'a> {
        live: [Option<Call<'a>>; SLOTS],
        fifo: VecDeque<usize>,
        capacity: usize,
        closed: bool,
    }

    impl Model<'_> {
        fn poll(&mut self, i: usize) {
            let call = self.live[i].as_mut().unwrap();
            call.bell = Arc::new(Bell(AtomicBool::new(false)));
            let waker = Waker::from(call.bell.clone());
            let mut cx = Context::from_waker(&waker);
            if let Poll::Ready(result) = call.future.as_mut().poll(&mut cx) {
                if i < WRITERS {
                    assert_eq!(result.is_none(), self.closed);
                    if let Some(id) = result {
                        assert!(self.fifo.len() < self.capacity);
                        self.fifo.push_back(id);
                    }
                } else {
                    assert!(self.closed || !self.fifo.is_empty());
                    assert_eq!(result, self.fifo.pop_front());
                }
                self.live[i] = None;
            }
        }

        fn settle(&mut self, start: usize) {
            let mut cursor = start;
            for _ in 0..SLOTS * SLOTS {
                let mut order = (cursor..cursor + SLOTS).map(|i| i % SLOTS);
                let next = order.find(|&i| {
                    self.live[i]
                        .as_ref()
                        .is_some_and(|call| call.bell.0.load(Ordering::Relaxed))
                });
                let Some(i) = next else {
                    for (j, slot) in self.live.iter().enumerate() {
                        if slot.is_some() {
                            assert!(!self.closed);
                            let required = if j < WRITERS { self.capacity } else { 0 };
                            assert_eq!(self.fifo.len(), required);
                        }
                    }
                    return;
                };
                self.poll(i);
                cursor = i + 1;
            }
            panic!("a fixed set of calls failed to settle");
        }
    }

    fn run(capacity: usize, steps: &[(u8, usize)], close: usize) {
        let (tx, rx) = channel::bounded(capacity);
        let mut model = Model {
            live: std::array::from_fn(|_| None),
            fifo: VecDeque::new(),
            capacity,
            closed: false,
        };
        for (id, &(op, i)) in steps.iter().enumerate() {
            if id == close {
                assert!(tx.close());
                model.closed = true;
            }
            match op {
                0..=3 => {
                    let send = &tx;
                    let recv = &rx;
                    model.live[i].get_or_insert_with(|| Call {
                        future: Box::pin(async move {
                            if i < WRITERS {
                                match send.send(id).await {
                                    Ok(()) => Some(id),
                                    Err(SendError(value)) => {
                                        assert_eq!(value, id);
                                        None
                                    }
                                }
                            } else {
                                recv.recv().await.ok()
                            }
                        }),
                        bell: Arc::new(Bell(AtomicBool::new(false))),
                    });
                    model.poll(i);
                }
                4 => model.live[i] = None,
                5 => match tx.try_send(id) {
                    Ok(()) => {
                        assert!(!model.closed);
                        model.fifo.push_back(id);
                    }
                    Err(TrySendError::Full(value)) => {
                        assert!(!model.closed);
                        assert_eq!(value, id);
                    }
                    Err(TrySendError::Closed(value)) => {
                        assert!(model.closed);
                        assert_eq!(value, id);
                    }
                },
                6 => match rx.try_recv() {
                    Ok(value) => assert_eq!(Some(value), model.fifo.pop_front()),
                    Err(TryRecvError::Empty) => assert!(!model.closed),
                    Err(TryRecvError::Closed) => assert!(model.closed && model.fifo.is_empty()),
                },
                _ => model.settle(i),
            }
            assert_eq!(tx.len(), model.fifo.len());
            assert!(tx.len() <= capacity);
        }
        model.settle(0);
        tx.close();
        model.closed = true;
        model.settle(0);
        for expected in model.fifo {
            assert_eq!(rx.try_recv(), Ok(expected));
        }
        assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
    }

    proptest! {
        #[test]
        fn pending_calls_settle_from_real_wakes_alone(
            capacity in 1usize..=4, close in 0usize..200,
            steps in prop::collection::vec((0u8..8, 0usize..SLOTS), 1..160),
        ) {
            run(capacity, &steps, close);
        }
    }
}

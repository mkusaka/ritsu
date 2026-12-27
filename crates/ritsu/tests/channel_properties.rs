//! A FIFO oracle with one outstanding call per direction. A selected
//! call that loses a race reserves the next unit until completion or drop.
use proptest::prelude::*;
use ritsu::channel::{self, RecvError, SendError, TryRecvError, TrySendError};
use std::{
    collections::VecDeque,
    future::Future,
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
    let mut fifo = VecDeque::new();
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
                    Err(TrySendError::Closed(index))
                } else if fifo.len() + usize::from(writer.protected) >= capacity {
                    Err(TrySendError::Full(index))
                } else {
                    fifo.push_back(index);
                    reader.supply();
                    Ok(())
                };
                assert_eq!(tx.try_send(index), expected);
            }
            1 => {
                let expected = if closed && fifo.is_empty() {
                    Err(TryRecvError::Closed)
                } else if !closed && fifo.len() <= usize::from(reader.protected) {
                    Err(TryRecvError::Empty)
                } else {
                    writer.supply();
                    Ok(fifo.pop_front().unwrap())
                };
                assert_eq!(rx.try_recv(), expected);
            }
            2 => {
                let start = || (index, Box::pin(tx.send(index)));
                let (id, pending) = offer.get_or_insert_with(start);
                let expected = if closed {
                    Poll::Ready(Err(SendError(*id)))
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
                    Poll::Ready(Ok(value))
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
                offer.get_or_insert_with(|| (index, Box::pin(tx.send(index))));
            }
            _ => {
                receive.get_or_insert_with(|| Box::pin(rx.recv()));
            }
        }
        assert_eq!(rx.len(), fifo.len());
        assert_eq!(tx.is_closed(), closed);
    }
    drop(offer);
    drop(receive);
    assert_eq!(tx.close(), !closed);
    for item in fifo {
        assert_eq!(rx.try_recv(), Ok(item));
    }
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
}

proptest! {
    #[test]
    fn bounded_fifo_matches_retries(capacity in 1usize..=4, close in 0usize..180,
        steps in prop::collection::vec(0u8..8, 1..160)) {
        trace(capacity, &steps, close);
    }
}

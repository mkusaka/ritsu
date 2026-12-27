//! Compare independently polled owned lock and semaphore calls with
//! a FIFO of waiting callers and grants reserved for repoll.
use proptest::prelude::*;
use ritsu::sync::{Mutex, Semaphore};
use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
};

const CLIENTS: usize = 5;

#[derive(Default)]
struct Count(AtomicUsize);
impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    New,
    Pending,
    Selected,
    Held,
}

fn trace<F: Future>(
    capacity: usize,
    start: impl Fn() -> F,
    immediate: impl Fn() -> Option<F::Output>,
    available: impl Fn() -> usize,
    mut use_guard: impl FnMut(&mut F::Output),
    steps: &[(u8, usize)],
) {
    use State::*;

    let mut calls: [Option<Pin<Box<F>>>; CLIENTS] = std::array::from_fn(|_| None);
    let mut held: [Option<F::Output>; CLIENTS] = std::array::from_fn(|_| None);
    let counters: [Arc<Count>; 2 * CLIENTS] = std::array::from_fn(|_| Arc::default());
    let mut expected = [0usize; 2 * CLIENTS];
    let mut observers = [0usize; CLIENTS];
    let mut state = [Idle; CLIENTS];
    let mut queue = VecDeque::new();
    let mut free = capacity;
    let cleanup = (0..CLIENTS).map(|id| (3, id));
    for (op, id) in steps.iter().copied().chain(cleanup) {
        match op {
            0 if state[id] == Idle => {
                calls[id] = Some(Box::pin(start()));
                state[id] = New;
            }
            1 | 2 if state[id] != Held => {
                if state[id] == Idle {
                    calls[id] = Some(Box::pin(start()));
                    state[id] = New;
                }
                let index = 2 * id + usize::from(op == 2);
                let waker = Waker::from(counters[index].clone());
                let call = calls[id].as_mut().unwrap();
                let result = call.as_mut().poll(&mut Context::from_waker(&waker));
                let granted = state[id] == Selected || (state[id] == New && free > 0);
                assert_eq!(result.is_ready(), granted);
                if let Poll::Ready(mut guard) = result {
                    if state[id] == New {
                        free -= 1;
                    }
                    calls[id] = None;
                    use_guard(&mut guard);
                    held[id] = Some(guard);
                    state[id] = Held;
                } else {
                    if state[id] == New {
                        queue.push_back(id);
                    }
                    observers[id] = index;
                    state[id] = Pending;
                }
            }
            3 => {
                calls[id] = None;
                held[id] = None;
                match state[id] {
                    Pending => queue.retain(|&k| k != id),
                    Held | Selected => {
                        if let Some(next) = queue.pop_front() {
                            expected[observers[next]] += 1;
                            state[next] = Selected;
                        } else {
                            free += 1;
                        }
                    }
                    _ => {}
                }
                state[id] = Idle;
            }
            4 if state[id] == Idle => {
                let grant = immediate();
                assert_eq!(grant.is_some(), free > 0);
                if let Some(mut guard) = grant {
                    use_guard(&mut guard);
                    held[id] = Some(guard);
                    state[id] = Held;
                    free -= 1;
                }
            }
            _ => {}
        }
        assert_eq!(available(), free);
        for (counter, hits) in counters.iter().zip(expected) {
            assert_eq!(counter.0.load(Ordering::Relaxed), hits);
        }
    }
    assert_eq!(free, capacity);
    assert!(queue.is_empty());
    assert!(counters.iter().all(|w| Arc::strong_count(w) == 1));
}

proptest! {
    #[test]
    fn owned_mutex_matches_fifo(steps in prop::collection::vec((0u8..5, 0usize..CLIENTS), 1..160)) {
        let lock = Arc::new(Mutex::new(0usize));
        let mut value = 0;
        trace(1, || lock.clone().lock_owned(), || lock.clone().try_lock_owned(),
            || usize::from(lock.try_lock().is_some()), |guard| {
                assert_eq!(**guard, value);
                value += 1;
                **guard = value;
            }, &steps);
        prop_assert_eq!(*lock.try_lock().unwrap(), value);
        prop_assert_eq!(Arc::strong_count(&lock), 1);
    }

    #[test]
    fn permits_match_fifo(capacity in 0usize..=CLIENTS,
        steps in prop::collection::vec((0u8..5, 0usize..CLIENTS), 1..160)) {
        let pool = Semaphore::new(capacity);
        trace(capacity, || pool.acquire(), || pool.try_acquire(), || pool.available_permits(),
            |_| {}, &steps);
    }
}

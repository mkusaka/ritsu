//! Compare independently polled owned lock and semaphore calls with
//! a FIFO of waiting callers and grants reserved for repoll.
use proptest::prelude::*;
use ritsu::sync::{Mutex, OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock, Semaphore};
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

// A blocked writer remains at the front while old readers leave. New
// readers cannot bypass it, even after the last reader reports and
// before the selected writer runs again. Without one in front, all readers
// hold their share at once, also those that are not polled again.
enum Guard {
    Read(OwnedRwLockReadGuard<usize>),
    Write(OwnedRwLockWriteGuard<usize>),
}

async fn acquire(lock: Arc<RwLock<usize>>, writing: bool) -> Guard {
    if writing {
        Guard::Write(lock.write_owned().await)
    } else {
        Guard::Read(lock.read_owned().await)
    }
}

fn rw_trace(steps: &[(u8, usize)]) {
    let lock = Arc::new(RwLock::new(0usize));
    let mut calls = [const { None }; CLIENTS];
    let mut held: [Option<Guard>; CLIENTS] = std::array::from_fn(|_| None);
    // Those that wait, and all that have a share, with whether they write.
    let mut queue = VecDeque::<(usize, bool)>::new();
    let mut shares = Vec::<(usize, bool)>::new();
    let mut value = 0usize;
    let mut cx = Context::from_waker(Waker::noop());
    let fits = |shares: &[(usize, bool)], writing: bool| {
        shares.is_empty() || !writing && !shares.iter().any(|share| share.1)
    };
    for &(op, id) in steps {
        if op == 2 {
            queue.retain(|&(entry, _)| entry != id);
            shares.retain(|&(entry, _)| entry != id);
            calls[id] = None;
            match held[id].take() {
                Some(Guard::Read(guard)) => assert_eq!(*guard, value),
                Some(Guard::Write(guard)) => assert_eq!(*guard, value),
                None => {}
            }
        } else if held[id].is_none() {
            let (writing, call) = calls[id].get_or_insert_with(|| {
                queue.push_back((id, op == 1));
                (op == 1, Box::pin(acquire(lock.clone(), op == 1)))
            });
            if queue.front() == Some(&(id, *writing)) && fits(&shares, *writing) {
                queue.pop_front();
                shares.push((id, *writing));
            }
            let result = call.as_mut().poll(&mut cx);
            assert_eq!(result.is_ready(), shares.contains(&(id, *writing)));
            if let Poll::Ready(mut grant) = result {
                match &mut grant {
                    Guard::Read(guard) => {
                        assert!(!*writing);
                        assert_eq!(**guard, value);
                    }
                    Guard::Write(guard) => {
                        assert!(*writing);
                        assert_eq!(**guard, value);
                        value += 1;
                        **guard = value;
                    }
                }
                calls[id] = None;
                held[id] = Some(grant);
            }
        }
        while let Some(&(next, writing)) = queue.front() {
            if !fits(&shares, writing) {
                break;
            }
            queue.pop_front();
            shares.push((next, writing));
        }
        for writing in [false, true] {
            let open = queue.is_empty() && fits(&shares, writing);
            let taken = if writing {
                lock.try_write().is_some()
            } else {
                lock.try_read().is_some()
            };
            assert_eq!(taken, open);
        }
    }
    drop(calls);
    drop(held);
    assert_eq!(Arc::strong_count(&lock), 1);
    assert_eq!(*lock.try_write().unwrap(), value);
}

proptest! {
    #[test]
    fn rwlock_matches_fifo(steps in prop::collection::vec((0u8..3, 0usize..CLIENTS), 1..160)) {
        rw_trace(&steps);
    }
}

// Listener selection is remembered until poll, but unlike a permit,
// cancelling a selected registration never transfers it to a peer.
fn listener_trace(steps: &[(u8, usize, usize)]) {
    let queue = ritsu::internal::WaitQueue::new();
    let mut calls = [const { None }; CLIENTS];
    let mut fifo = VecDeque::new();
    let mut observers = [None; CLIENTS];
    let counters: [Arc<Count>; CLIENTS] = std::array::from_fn(|_| Arc::default());
    let mut expected = [0usize; CLIENTS];
    for &(op, id, observer) in steps {
        match op {
            0 | 1 => {
                calls[id] = None;
                fifo.retain(|&k| k != id);
                observers[id] = None;
                if op == 0 {
                    calls[id] = Some(queue.register());
                    fifo.push_back(id);
                }
            }
            2 | 3 => {
                if let Some(call) = calls[id].as_mut() {
                    let waker = Waker::from(counters[observer].clone());
                    let ready = Pin::new(call).poll(&mut Context::from_waker(&waker));
                    assert_eq!(ready.is_ready(), !fifo.contains(&id));
                    if ready.is_ready() {
                        calls[id] = None;
                    } else {
                        observers[id] = Some(observer);
                    }
                }
            }
            _ => {
                let count = if op == 4 {
                    assert_eq!(queue.wake_one(), !fifo.is_empty());
                    usize::from(!fifo.is_empty())
                } else {
                    assert_eq!(queue.wake_all(), fifo.len());
                    fifo.len()
                };
                for id in fifo.drain(..count) {
                    if let Some(i) = observers[id].take() {
                        expected[i] += 1;
                    }
                }
            }
        }
        assert_eq!(queue.len(), fifo.len());
        assert_eq!(queue.is_empty(), fifo.is_empty());
        for (counter, hits) in counters.iter().zip(expected) {
            assert_eq!(counter.0.load(Ordering::Relaxed), hits);
        }
    }
    drop(calls);
    assert!(queue.is_empty());
    assert!(counters.iter().all(|w| Arc::strong_count(w) == 1));
}

fn observer_trace(steps: &[(u8, usize)]) {
    let counters: [Arc<Count>; CLIENTS] = std::array::from_fn(|_| Arc::default());
    let wakers = counters.each_ref().map(|c| Waker::from(c.clone()));
    let mut expected = [0usize; CLIENTS];
    let mut slot = ritsu::internal::AtomicWaker::new();
    let mut current = None;
    for &(op, id) in steps {
        match op {
            0 | 1 => {
                slot.register(&wakers[id]);
                current = Some(id);
            }
            2 => {
                slot.wake();
                if let Some(i) = current.take() {
                    expected[i] += 1;
                }
            }
            3 => {
                let taken = slot.take();
                assert_eq!(taken.is_some(), current.is_some());
                if let Some(i) = current.take() {
                    assert!(taken.unwrap().will_wake(&wakers[i]));
                }
            }
            _ => {
                slot = ritsu::internal::AtomicWaker::new();
                current = None;
            }
        }
        for (i, counter) in counters.iter().enumerate() {
            assert_eq!(counter.0.load(Ordering::Relaxed), expected[i]);
            let references = 2 + usize::from(current == Some(i));
            assert_eq!(Arc::strong_count(counter), references);
        }
    }
    drop(slot);
    drop(wakers);
    assert!(counters.iter().all(|w| Arc::strong_count(w) == 1));
}

proptest! {
    #[test]
    fn registered_listeners_follow_fifo(
        steps in prop::collection::vec((0u8..6, 0usize..CLIENTS, 0usize..CLIENTS), 1..160)
    ) {
        listener_trace(&steps);
    }

    #[test]
    fn observer_owns_one_registration(
        steps in prop::collection::vec((0u8..5, 0usize..CLIENTS), 1..160)
    ) {
        observer_trace(&steps);
    }
}

// A manual poll drives the running initializer. Other contenders need
// the turn even after publication if they had already queued for it.
fn initialization(steps: &[(u8, usize)]) {
    use ritsu::sync::OnceCell;
    use std::{cell::RefCell, future::poll_fn};

    let cell = OnceCell::new();
    let starts = RefCell::new(Vec::new());
    let outcome = RefCell::new([Poll::Pending; CLIENTS]);
    let mut calls: [Option<_>; CLIENTS] = std::array::from_fn(|_| None);
    let mut queue = VecDeque::new();
    let mut running = None;
    let mut published = None;
    let mut expected_starts = Vec::new();
    let mut cx = Context::from_waker(Waker::noop());
    let observer = Arc::new(Count::default());
    let waker = Waker::from(observer.clone());
    let mut watch = std::pin::pin!(cell.wait());
    let mut watch_cx = Context::from_waker(&waker);
    assert!(watch.as_mut().poll(&mut watch_cx).is_pending());
    for (step, &(op, id)) in steps.iter().enumerate() {
        if op == 0 {
            calls[id] = None;
            queue.retain(|&other| other != id);
            if running == Some(id) {
                running = None;
            }
        } else {
            let result = match op {
                1 | 2 => Poll::Pending,
                3 => Poll::Ready(Err(step)),
                _ => Poll::Ready(Ok(step)),
            };
            outcome.borrow_mut()[id] = result;
            let events = &starts;
            let ready = &outcome;
            let init = move || {
                events.borrow_mut().push(id);
                poll_fn(move |_| ready.borrow()[id])
            };
            let call = calls[id].get_or_insert_with(|| Box::pin(cell.get_or_try_init(init)));
            let want = if let Some(value) = published.filter(|_| !queue.contains(&id)) {
                Poll::Ready(Ok(value))
            } else {
                if !queue.contains(&id) {
                    queue.push_back(id);
                }
                if queue.front() != Some(&id) {
                    Poll::Pending
                } else if let Some(value) = published {
                    Poll::Ready(Ok(value))
                } else {
                    if running.is_none() {
                        running = Some(id);
                        expected_starts.push(id);
                    }
                    if let Poll::Ready(Ok(value)) = result {
                        published = Some(value);
                    }
                    result
                }
            };
            assert_eq!(call.as_mut().poll(&mut cx).map(|r| r.copied()), want);
            if want.is_ready() {
                calls[id] = None;
                if queue.front() == Some(&id) {
                    queue.pop_front();
                    running = None;
                }
            }
        }
        assert_eq!(cell.get().copied(), published);
        assert_eq!(*starts.borrow(), expected_starts);
        let signals = observer.0.load(Ordering::Relaxed);
        assert_eq!(signals, usize::from(published.is_some()));
    }
    drop(calls);
    let mut set = std::pin::pin!(cell.set(steps.len()));
    let want = published.map_or(Ok(()), |_| Err(steps.len()));
    assert_eq!(set.as_mut().poll(&mut cx), Poll::Ready(want));
    let final_value = published.unwrap_or(steps.len());
    assert_eq!(observer.0.load(Ordering::Relaxed), 1);
    assert_eq!(watch.as_mut().poll(&mut cx), Poll::Ready(&final_value));
}

proptest! {
    #[test]
    fn initializers_serialize_and_publish_once(
        steps in prop::collection::vec((0u8..5, 0usize..CLIENTS), 1..100)
    ) {
        initialization(&steps);
    }
}

// A selected signal and a stored signal are distinct. Only the stored
// signal coalesces. Cancelling a selected waiter may have to do either.
fn signals(mut stored: bool, steps: &[(u8, usize, usize)]) {
    use State::*;

    let flag = ritsu::sync::AutoResetEvent::new(stored);
    let mut calls = [const { None }; CLIENTS];
    let mut states = [Idle; CLIENTS];
    let mut queue = VecDeque::new();
    let counters: [Arc<Count>; CLIENTS] = std::array::from_fn(|_| Arc::default());
    let mut observers = [0; CLIENTS];
    let mut expected = [0; CLIENTS];
    let cleanup = (0..CLIENTS).map(|id| (0, id, 0));
    for (op, id, index) in steps.iter().copied().chain(cleanup) {
        let mut issue = false;
        match op {
            0 | 1 => {
                calls[id] = None;
                issue = states[id] == Selected;
                queue.retain(|&client| client != id);
                states[id] = Idle;
                if op == 1 {
                    calls[id] = Some(flag.wait());
                    states[id] = New;
                }
            }
            2 | 3 => {
                let call = calls[id].get_or_insert_with(|| flag.wait());
                let waker = Waker::from(counters[index].clone());
                let result = Pin::new(call).poll(&mut Context::from_waker(&waker));
                assert_eq!(result.is_ready(), states[id] == Selected || stored);
                if result.is_ready() {
                    if states[id] != Selected {
                        stored = false;
                    }
                    calls[id] = None;
                    states[id] = Idle;
                } else {
                    if states[id] != Pending {
                        queue.push_back(id);
                    }
                    observers[id] = index;
                    states[id] = Pending;
                }
            }
            4 => {
                assert_eq!(flag.try_wait(), stored);
                stored = false;
            }
            _ => {
                flag.set();
                issue = true;
            }
        }
        if issue {
            if let Some(chosen) = queue.pop_front() {
                states[chosen] = Selected;
                expected[observers[chosen]] += 1;
            } else {
                stored = true;
            }
        }
        assert_eq!(flag.is_set(), stored);
        for (i, counter) in counters.iter().enumerate() {
            assert_eq!(counter.0.load(Ordering::Relaxed), expected[i]);
            let held = queue.iter().filter(|&&k| observers[k] == i).count();
            assert_eq!(Arc::strong_count(counter), 1 + held);
        }
    }
    assert_eq!(flag.try_wait(), stored);
    assert!(!flag.try_wait());
}

proptest! {
    #[test]
    fn selected_signal_follows_cancellation_and_only_free_signals_merge(
        raised in any::<bool>(),
        steps in prop::collection::vec((0u8..7, 0usize..CLIENTS, 0usize..CLIENTS), 1..160)
    ) {
        signals(raised, &steps);
    }
}

// Two FIFOs share each wait. A single notification is transferable
// until lock reacquisition. A broadcast never transfers to a late arrival.
fn condition_waits(steps: &[(u8, usize, usize)]) {
    use ritsu::sync::Condvar;

    let lock = Mutex::new(0);
    let condition = Condvar::new();
    let counters: [Arc<Count>; CLIENTS] = std::array::from_fn(|_| Arc::default());
    let mut observers = [0usize; CLIENTS];
    let mut expected = [0usize; CLIENTS];
    let mut calls: [Option<_>; CLIENTS] = std::array::from_fn(|_| None);
    let mut sleeping = VecDeque::new();
    let mut reclaiming = VecDeque::new();
    let mut single = [false; CLIENTS];
    let mut blocker = None;
    let mut completed = 0;
    let end = (0..CLIENTS).map(|id| (1, id, 0));
    for (op, id, observer) in steps.iter().copied().chain(end) {
        let waker = Waker::from(counters[observer].clone());
        let mut cx = Context::from_waker(&waker);
        let mut release_lock = false;
        let mut send_one = false;
        match op {
            0 if calls[id].is_none() => {
                if let Some(guard) = lock.try_lock() {
                    let mut wait = Box::pin(condition.wait(guard));
                    assert!(wait.as_mut().poll(&mut cx).is_pending());
                    calls[id] = Some(wait);
                    sleeping.push_back(id);
                    observers[id] = observer;
                }
            }
            1 => {
                calls[id] = None;
                send_one = std::mem::take(&mut single[id]);
                sleeping.retain(|&i| i != id);
                release_lock = blocker.is_none() && reclaiming.front() == Some(&id);
                reclaiming.retain(|&i| i != id);
            }
            2 => {
                send_one = condition.notify_one();
                assert_eq!(send_one, !sleeping.is_empty());
            }
            3 => {
                assert_eq!(condition.notify_all(), sleeping.len());
                for i in sleeping.drain(..) {
                    expected[observers[i]] += 1;
                }
            }
            4 => {
                if blocker.is_some() {
                    blocker = None;
                    release_lock = true;
                } else {
                    blocker = lock.try_lock();
                }
            }
            _ => {
                if let Some(call) = calls[id].as_mut() {
                    if !sleeping.contains(&id) && !reclaiming.contains(&id) {
                        reclaiming.push_back(id);
                    }
                    let ready = blocker.is_none() && reclaiming.front() == Some(&id);
                    let result = call.as_mut().poll(&mut cx);
                    assert_eq!(result.is_ready(), ready);
                    if let Poll::Ready(mut guard) = result {
                        assert_eq!(*guard, completed);
                        *guard += 1;
                        completed += 1;
                        calls[id] = None;
                        single[id] = false;
                        reclaiming.pop_front();
                        release_lock = true;
                    } else {
                        observers[id] = observer;
                    }
                }
            }
        }
        if release_lock {
            if let Some(&next) = reclaiming.front() {
                expected[observers[next]] += 1;
            }
        }
        if send_one {
            if let Some(next) = sleeping.pop_front() {
                single[next] = true;
                expected[observers[next]] += 1;
            }
        }
        let free = blocker.is_none() && reclaiming.is_empty();
        assert_eq!(lock.try_lock().is_some(), free);
        for (counter, hits) in counters.iter().zip(expected) {
            assert_eq!(counter.0.load(Ordering::Relaxed), hits);
        }
    }
    drop(blocker);
    assert_eq!(*lock.try_lock().unwrap(), completed);
    assert!(counters.iter().all(|w| Arc::strong_count(w) == 1));
}

proptest! {
    #[test]
    fn condition_signal_survives_until_successful_reacquisition(
        steps in prop::collection::vec((0u8..8, 0usize..CLIENTS, 0usize..CLIENTS), 1..160)
    ) {
        condition_waits(&steps);
    }
}

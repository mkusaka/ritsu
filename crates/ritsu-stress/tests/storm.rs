//! Channels and locks used by tasks on worker threads, with operations that
//! are dropped at random polls and by short timeouts.

use ritsu::channel::{self, broadcast, priority, rendezvous, spsc, watch};
use ritsu::primitives::{Notify, Semaphore};
use ritsu::sync::{Barrier, CancellationToken, Condvar, Mutex, OnceCell, Phaser, RwLock};
use ritsu::Runtime;
use ritsu_stress::adapter::{admit, join, Handle, Outcome, CONSTRUCTORS};
use ritsu_stress::chaos::{block_on, maybe, pause};
use ritsu_stress::harness::lock;
use ritsu_stress::{note, stress, Probe, Rng};
use std::{
    collections::{BTreeSet, VecDeque},
    future::Future,
    sync::{
        atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering},
        Arc, Mutex as Cell,
    },
    task::Poll,
};

/// More task slots per worker than any case uses.
const ROOM: usize = 32;

fn runtime(rng: &mut Rng) -> Runtime {
    let (name, make) = CONSTRUCTORS[rng.below(CONSTRUCTORS.len())];
    let workers = rng.range(1, 4);
    note(|| format!("Runtime::{name} with {workers} workers"));
    make(workers, ROOM).unwrap()
}

fn go<F>(runtime: &Runtime, future: F) -> Handle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let mut future = Some(future);
    // There is always room, so the first attempt succeeds.
    block_on(admit(&runtime.spawner(), move || future.take().unwrap()))
}

fn finish<T: Send + 'static>(handle: Handle<T>) -> T {
    match block_on(join(handle)) {
        Outcome::Done(value) => value,
        Outcome::Stopped => panic!("a task failed"),
    }
}

/// Producer and sequence number.
type Item = (usize, usize);

enum Tx {
    Mpmc(channel::Sender<Item>),
    Spsc(spsc::Sender<Item>),
    Priority(priority::Sender<Item>),
    Meeting(rendezvous::Sender<Item>),
    #[cfg(target_has_atomic = "64")]
    Mailbox(ritsu::mailbox::Sender<Item>),
}
enum Rx {
    Mpmc(channel::Receiver<Item>),
    Single(channel::mpsc::Receiver<Item>),
    Priority(priority::Receiver<Item>),
    Meeting(rendezvous::Receiver<Item>),
    #[cfg(target_has_atomic = "64")]
    Mailbox(ritsu::mailbox::Receiver<Item>),
}
impl Tx {
    fn another(&self) -> Option<Self> {
        Some(match self {
            Self::Mpmc(tx) => Self::Mpmc(tx.clone()),
            Self::Spsc(_) => return None,
            Self::Priority(tx) => Self::Priority(tx.clone()),
            Self::Meeting(tx) => Self::Meeting(tx.clone()),
            #[cfg(target_has_atomic = "64")]
            Self::Mailbox(tx) => Self::Mailbox(tx.clone()),
        })
    }
    async fn send(&mut self, item: Item) -> bool {
        match self {
            Self::Mpmc(tx) => tx.send(item).await.is_ok(),
            Self::Spsc(tx) => tx.send(item).await.is_ok(),
            Self::Priority(tx) => tx.send((item.1 % 3) as u8, item).await.is_ok(),
            Self::Meeting(tx) => tx.send(item).await.is_ok(),
            #[cfg(target_has_atomic = "64")]
            Self::Mailbox(tx) => tx.send(item).await.is_ok(),
        }
    }
}
impl Rx {
    fn another(&self) -> Option<Self> {
        Some(match self {
            Self::Mpmc(rx) => Self::Mpmc(rx.clone()),
            Self::Priority(rx) => Self::Priority(rx.clone()),
            Self::Meeting(rx) => Self::Meeting(rx.clone()),
            _ => return None,
        })
    }
    async fn recv(&mut self) -> Option<Item> {
        match self {
            Self::Mpmc(rx) => rx.recv().await.ok(),
            Self::Single(rx) => rx.recv().await.ok(),
            Self::Priority(rx) => rx.recv().await.ok().map(|(_, item)| item),
            Self::Meeting(rx) => rx.recv().await.ok(),
            #[cfg(target_has_atomic = "64")]
            Self::Mailbox(rx) => rx.recv().await.ok(),
        }
    }
    /// Receive on a thread of its own, if this kind can.
    fn drain_blocking(self, batch: bool) -> Result<Vec<Item>, Self> {
        let mut items = Vec::new();
        let mut buffer = VecDeque::new();
        match self {
            Self::Mpmc(rx) if batch => {
                while rx.recv_batch_blocking(&mut buffer).is_ok() {
                    items.extend(buffer.drain(..));
                }
            }
            Self::Mpmc(rx) => items.extend(std::iter::from_fn(|| rx.recv_blocking().ok())),
            Self::Single(mut rx) if batch => {
                while rx.recv_batch_blocking(&mut buffer).is_ok() {
                    items.extend(buffer.drain(..));
                }
            }
            Self::Single(mut rx) => items.extend(std::iter::from_fn(|| rx.recv_blocking().ok())),
            other => return Err(other),
        }
        Ok(items)
    }
}

fn open(rng: &mut Rng) -> (Tx, Rx) {
    let capacity = rng.range(1, 5);
    let kind = rng.below(7);
    note(|| format!("channel kind {kind}, capacity {capacity}"));
    match kind {
        0 => {
            let (tx, rx) = channel::bounded(capacity);
            (Tx::Mpmc(tx), Rx::Mpmc(rx))
        }
        1 => {
            let (tx, rx) = channel::unbounded();
            (Tx::Mpmc(tx), Rx::Mpmc(rx))
        }
        2 => {
            let (tx, rx) = channel::mpsc::bounded(capacity);
            (Tx::Mpmc(tx), Rx::Single(rx))
        }
        3 => {
            let (tx, rx) = spsc::bounded(capacity);
            (Tx::Spsc(tx), Rx::Single(rx))
        }
        4 => {
            let (tx, rx) = priority::bounded(capacity);
            (Tx::Priority(tx), Rx::Priority(rx))
        }
        #[cfg(target_has_atomic = "64")]
        5 => {
            let (tx, rx) = ritsu::mailbox::channel();
            (Tx::Mailbox(tx), Rx::Mailbox(rx))
        }
        _ => {
            let (tx, rx) = rendezvous::channel();
            (Tx::Meeting(tx), Rx::Meeting(rx))
        }
    }
}

#[test]
fn channel_storm() {
    stress("channel_storm", |rng| {
        let runtime = runtime(rng);
        let (tx, rx) = open(rng);
        let ordered = !matches!(tx, Tx::Priority(_));
        // A receiver can take a value before a dropped send learns about it.
        let direct = matches!(tx, Tx::Meeting(_));
        // Some consumers stop early, so accepted values may stay behind.
        let early = rng.chance(20);
        let mut producers = Vec::new();
        let mut txs = vec![tx];
        while txs.len() < 4 && rng.chance(70) {
            let Some(more) = txs[0].another() else { break };
            txs.push(more);
        }
        for (id, mut tx) in txs.into_iter().enumerate() {
            let mut rng = rng.fork();
            producers.push(go(&runtime, async move {
                let (mut accepted, mut unsure) = (Vec::new(), Vec::new());
                for sequence in 0..rng.range(1, 60) {
                    match maybe(&mut rng, tx.send((id, sequence))).await {
                        Some(true) => accepted.push((id, sequence)),
                        Some(false) => break,
                        None => unsure.push((id, sequence)),
                    }
                }
                (accepted, unsure)
            }));
        }
        let mut rxs = vec![rx];
        while rxs.len() < 3 && rng.chance(60) {
            let Some(more) = rxs[0].another() else { break };
            rxs.push(more);
        }
        let mut consumers = Vec::new();
        let mut threads = Vec::new();
        for mut rx in rxs {
            if !early && rng.chance(30) {
                let batch = rng.chance(50);
                match rx.try_thread(batch) {
                    Ok(thread) => {
                        threads.push(thread);
                        continue;
                    }
                    Err(other) => rx = other,
                }
            }
            let mut rng = rng.fork();
            consumers.push(go(&runtime, async move {
                let mut items = Vec::new();
                let limit = if early { rng.below(30) } else { usize::MAX };
                while items.len() < limit {
                    match maybe(&mut rng, rx.recv()).await {
                        Some(Some(item)) => items.push(item),
                        Some(None) => break,
                        None => {}
                    }
                }
                items
            }));
        }
        let (mut accepted, mut unsure) = (BTreeSet::new(), BTreeSet::new());
        for producer in producers {
            let (sure, other) = finish(producer);
            accepted.extend(sure);
            unsure.extend(other);
        }
        let mut lists: Vec<_> = consumers.into_iter().map(finish).collect();
        lists.extend(threads.into_iter().map(|t| t.join().unwrap()));
        let mut received = BTreeSet::new();
        for list in lists {
            let mut last = [None; 4];
            for (producer, sequence) in list {
                assert!(received.insert((producer, sequence)), "received twice");
                if ordered {
                    assert!(last[producer] < Some(sequence), "out of order");
                    last[producer] = Some(sequence);
                }
            }
        }
        if !early {
            let lost: Vec<_> = accepted.difference(&received).collect();
            assert!(lost.is_empty(), "lost {lost:?}");
        }
        for item in received.difference(&accepted) {
            assert!(
                direct && unsure.contains(item),
                "{item:?} was never accepted"
            );
        }
        runtime.shutdown();
    });
}

impl Rx {
    fn try_thread(self, batch: bool) -> Result<std::thread::JoinHandle<Vec<Item>>, Self> {
        if !matches!(self, Self::Mpmc(_) | Self::Single(_)) {
            return Err(self);
        }
        Ok(std::thread::spawn(move || {
            self.drain_blocking(batch).ok().expect("checked above")
        }))
    }
}

/// Threads that never wait compete with a single waiting operation. Whatever
/// they do, a poll after a wake finds nothing at most once.
#[test]
fn a_waiter_is_overtaken_at_most_once() {
    fn served<T>(probe: &mut Probe<'_, T>) -> T {
        let mut misses = 0;
        loop {
            if !probe.woken() {
                std::hint::spin_loop();
                continue;
            }
            let first = !probe.polled();
            match probe.poll(false) {
                Poll::Ready(value) => return value,
                Poll::Pending => misses += usize::from(!first),
            }
            assert!(misses <= 1, "overtaken {misses} times");
        }
    }
    stress("a_waiter_is_overtaken_at_most_once", |rng| {
        let done = Arc::new(AtomicBool::new(false));
        let rounds = rng.range(1, 100);
        let rivals = rng.range(1, 4);
        let capacity = rng.range(1, 4);
        let kind = rng.below(3);
        note(|| format!("kind {kind}, {rivals} rivals, capacity {capacity}"));
        std::thread::scope(|scope| {
            // Stop the rivals even if an assertion fails.
            struct Stop(Arc<AtomicBool>);
            impl Drop for Stop {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let _stop = Stop(done.clone());
            let running = |done: &Arc<AtomicBool>| {
                std::thread::yield_now();
                !done.load(Ordering::Relaxed)
            };
            match kind {
                // One waiting sender against try_send.
                0 => {
                    let (tx, rx) = channel::bounded(capacity);
                    for _ in 0..rivals {
                        let (tx, done) = (tx.clone(), done.clone());
                        scope.spawn(move || {
                            while running(&done) {
                                let _ = tx.try_send(());
                            }
                        });
                    }
                    let done = done.clone();
                    scope.spawn(move || {
                        while running(&done) {
                            let _ = rx.try_recv();
                        }
                    });
                    for _ in 0..rounds {
                        served(&mut Probe::new(tx.send(()))).unwrap();
                    }
                }
                // One waiting receiver against try_recv.
                1 => {
                    let (tx, rx) = channel::bounded(capacity);
                    for _ in 0..rivals {
                        let (rx, done) = (rx.clone(), done.clone());
                        scope.spawn(move || {
                            while running(&done) {
                                let _ = rx.try_recv();
                            }
                        });
                    }
                    let done = done.clone();
                    scope.spawn(move || {
                        while running(&done) {
                            let _ = tx.try_send(());
                        }
                    });
                    for _ in 0..rounds {
                        served(&mut Probe::new(rx.recv())).unwrap();
                    }
                }
                // The same without a buffer. Offers are never withdrawn.
                _ => {
                    let (tx, rx) = rendezvous::channel();
                    for _ in 0..rivals {
                        let (rx, done) = (rx.clone(), done.clone());
                        scope.spawn(move || {
                            while running(&done) {
                                let _ = rx.try_recv();
                            }
                        });
                    }
                    scope.spawn(move || while block_on(tx.send(())).is_ok() {});
                    for _ in 0..rounds {
                        served(&mut Probe::new(rx.recv())).unwrap();
                    }
                    rx.close();
                }
            }
        });
    });
}

#[test]
fn fanout_storm() {
    stress("fanout_storm", |rng| {
        let runtime = runtime(rng);
        let capacity = rng.range(1, 8);
        let count = rng.range(1, 200);
        let (tx, rx) = broadcast::channel(capacity);
        let (latest_tx, latest_rx) = watch::channel(0);
        let mut tasks = Vec::new();
        for _ in 0..rng.range(1, 4) {
            let (mut rx, mut dice) = (rx.clone(), rng.fork());
            tasks.push(go(&runtime, async move {
                let mut next = 0;
                loop {
                    match maybe(&mut dice, rx.recv()).await {
                        None => {}
                        Some(Ok(value)) => {
                            assert_eq!(*value, next, "broadcast order");
                            next += 1;
                        }
                        Some(Err(broadcast::RecvError::Lagged(missed))) => next += missed as usize,
                        Some(Err(broadcast::RecvError::Closed)) => break,
                    }
                }
                assert_eq!(next, count, "values disappeared");
            }));
            let (mut rx, mut dice) = (latest_rx.clone(), rng.fork());
            tasks.push(go(&runtime, async move {
                let mut last = 0;
                loop {
                    match maybe(&mut dice, rx.changed()).await {
                        None => {}
                        Some(Ok(value)) => {
                            assert!(*value > last, "watch went back");
                            last = *value;
                        }
                        Some(Err(_)) => break,
                    }
                }
                assert_eq!(last, count, "the last update was missed");
            }));
        }
        drop((rx, latest_rx));
        let mut rng = rng.fork();
        tasks.push(go(&runtime, async move {
            for value in 0..count {
                tx.send(value).unwrap();
                latest_tx.send(value + 1).unwrap();
                pause(rng.below(2)).await;
            }
        }));
        tasks.into_iter().for_each(finish);
        runtime.shutdown();
    });
}

#[test]
fn lock_storm() {
    stress("lock_storm", |rng| {
        let runtime = runtime(rng);
        let permits = rng.range(1, 3);
        let shared = Arc::new((
            Mutex::new(0usize),
            RwLock::new(0usize),
            Semaphore::new(permits),
            // Holders of a permit, readers, and writers.
            [const { AtomicIsize::new(0) }; 3],
        ));
        let mut tasks = Vec::new();
        for _ in 0..rng.range(2, 8) {
            let (shared, mut rng) = (shared.clone(), rng.fork());
            tasks.push(go(&runtime, async move {
                let (mutex, rwlock, pool, [holders, readers, writers]) = &*shared;
                let (mut locked, mut written) = (0, 0);
                for _ in 0..rng.range(1, 60) {
                    let hold = rng.below(3);
                    match rng.below(5) {
                        0 => {
                            if let Some(mut guard) = maybe(&mut rng, mutex.lock()).await {
                                let before = *guard;
                                pause(hold).await;
                                *guard = before + 1;
                                locked += 1;
                            }
                        }
                        1 => {
                            if let Some(_guard) = maybe(&mut rng, rwlock.read()).await {
                                readers.fetch_add(1, Ordering::SeqCst);
                                assert_eq!(writers.load(Ordering::SeqCst), 0);
                                pause(hold).await;
                                readers.fetch_sub(1, Ordering::SeqCst);
                            }
                        }
                        2 => {
                            if let Some(mut guard) = maybe(&mut rng, rwlock.write()).await {
                                assert_eq!(writers.fetch_add(1, Ordering::SeqCst), 0);
                                assert_eq!(readers.load(Ordering::SeqCst), 0);
                                pause(hold).await;
                                *guard += 1;
                                written += 1;
                                writers.fetch_sub(1, Ordering::SeqCst);
                            }
                        }
                        3 => {
                            let _ = mutex.try_lock().map(|mut guard| {
                                *guard += 1;
                                locked += 1;
                            });
                            drop(rwlock.try_read());
                        }
                        _ => {
                            if let Some(_permit) = maybe(&mut rng, pool.acquire()).await {
                                let count = holders.fetch_add(1, Ordering::SeqCst);
                                assert!(count < permits as isize, "too many permits");
                                pause(hold).await;
                                holders.fetch_sub(1, Ordering::SeqCst);
                            }
                        }
                    }
                }
                (locked, written)
            }));
        }
        let totals = tasks.into_iter().map(finish);
        let (locked, written) = totals.fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1));
        assert_eq!(
            *shared.0.try_lock().expect("the mutex stayed closed"),
            locked
        );
        assert_eq!(
            *shared.1.try_write().expect("the lock stayed closed"),
            written
        );
        assert_eq!(shared.2.available_permits(), permits);
        runtime.shutdown();
    });
}

/// Every consumer waits for a signal only after it found nothing. A signal
/// lost by a dropped wait leaves items behind and hangs.
#[test]
fn notify_storm() {
    stress("notify_storm", |rng| {
        let runtime = runtime(rng);
        let total = rng.range(1, 200);
        let shared = Arc::new((Notify::new(), Cell::new(0), AtomicUsize::new(0)));
        let mut tasks = Vec::new();
        for _ in 0..rng.range(1, 4) {
            let (shared, mut rng) = (shared.clone(), rng.fork());
            tasks.push(go(&runtime, async move {
                let (signal, items, taken) = &*shared;
                while taken.load(Ordering::SeqCst) < total {
                    let found = {
                        let mut items = lock(items);
                        let found = *items > 0;
                        *items -= usize::from(found);
                        found
                    };
                    if found {
                        if taken.fetch_add(1, Ordering::SeqCst) + 1 == total {
                            // Pass the end on to the other consumers.
                            signal.notify_one();
                        }
                        continue;
                    }
                    maybe(&mut rng, signal.notified()).await;
                }
                signal.notify_one();
            }));
        }
        let producer = shared.clone();
        let mut rng = rng.fork();
        tasks.push(go(&runtime, async move {
            for _ in 0..total {
                *lock(&producer.1) += 1;
                producer.0.notify_one();
                pause(rng.below(2)).await;
            }
        }));
        tasks.into_iter().for_each(finish);
        runtime.shutdown();
    });
}

/// A bounded buffer from two condition variables.
#[test]
fn condvar_storm() {
    stress("condvar_storm", |rng| {
        let runtime = runtime(rng);
        let limit = rng.range(1, 3);
        let (producers, consumers, each) = (rng.range(1, 3), rng.range(1, 3), rng.range(1, 60));
        let total = producers * each;
        let shared = Arc::new((
            Mutex::new((VecDeque::new(), 0usize)),
            Condvar::new(),
            Condvar::new(),
        ));
        let mut tasks = Vec::new();
        for id in 0..producers {
            let (shared, mut rng) = (shared.clone(), rng.fork());
            tasks.push(go(&runtime, async move {
                let (buffer, filled, freed) = &*shared;
                let mut sent = 0;
                while sent < each {
                    let guard = buffer.lock().await;
                    let wait = freed.wait_while(guard, |(queue, _)| queue.len() >= limit);
                    if let Some(mut guard) = maybe(&mut rng, wait).await {
                        guard.0.push_back((id, sent));
                        sent += 1;
                        filled.notify_one();
                    }
                }
            }));
        }
        let received = Arc::new(Cell::new(BTreeSet::new()));
        for _ in 0..consumers {
            let (shared, mut rng) = (shared.clone(), rng.fork());
            let received = received.clone();
            tasks.push(go(&runtime, async move {
                let (buffer, filled, freed) = &*shared;
                loop {
                    let guard = buffer.lock().await;
                    let wait = filled
                        .wait_while(guard, |(queue, taken)| queue.is_empty() && *taken < total);
                    let Some(mut guard) = maybe(&mut rng, wait).await else {
                        continue;
                    };
                    let Some(item) = guard.0.pop_front() else {
                        break;
                    };
                    assert!(lock(&received).insert(item));
                    guard.1 += 1;
                    freed.notify_one();
                    if guard.1 == total {
                        filled.notify_all();
                    }
                }
            }));
        }
        tasks.into_iter().for_each(finish);
        assert_eq!(lock(&received).len(), total);
        runtime.shutdown();
    });
}

#[test]
fn rounds_storm() {
    stress("rounds_storm", |rng| {
        let runtime = runtime(rng);
        let (count, rounds) = (rng.range(1, 6), rng.range(1, 30));
        let shared = Arc::new((Barrier::new(count), AtomicUsize::new(0)));
        let phaser = Phaser::new();
        let mut tasks = Vec::new();
        // Enroll everyone before the first arrival can end a phase.
        let parties: Vec<_> = (0..count).map(|_| phaser.register().unwrap()).collect();
        for mut party in parties {
            let shared = shared.clone();
            tasks.push(go(&runtime, async move {
                for _ in 0..rounds {
                    if shared.0.wait().await.is_leader() {
                        shared.1.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }));
            let mut rng = rng.fork();
            tasks.push(go(&runtime, async move {
                let mut phase = 0;
                while phase < rounds as u64 {
                    // A dropped wait keeps the arrival, so just try again.
                    if let Some(next) = maybe(&mut rng, party.arrive_and_wait()).await {
                        phase += 1;
                        assert_eq!(next, Some(phase));
                    }
                }
            }));
        }
        tasks.into_iter().for_each(finish);
        assert_eq!(
            shared.1.load(Ordering::SeqCst),
            rounds,
            "one leader per round"
        );
        assert_eq!(phaser.registered(), 0);
        runtime.shutdown();
    });
}

#[test]
fn once_and_token_storm() {
    stress("once_and_token_storm", |rng| {
        let runtime = runtime(rng);
        let token = CancellationToken::new();
        let shared = Arc::new((OnceCell::new(), AtomicBool::new(false)));
        let mut tasks = Vec::new();
        for id in 0..rng.range(1, 8) {
            let (token, shared, mut rng) = (token.clone(), shared.clone(), rng.fork());
            tasks.push(go(&runtime, async move {
                let (cell, running) = &*shared;
                let value = loop {
                    let polls = rng.below(4);
                    let fails = rng.chance(20);
                    let init = || async move {
                        struct Reset<'a>(&'a AtomicBool);
                        impl Drop for Reset<'_> {
                            fn drop(&mut self) {
                                self.0.store(false, Ordering::SeqCst);
                            }
                        }
                        assert!(!running.swap(true, Ordering::SeqCst), "two initializers");
                        let _reset = Reset(running);
                        pause(polls).await;
                        if fails {
                            Err(())
                        } else {
                            Ok(id)
                        }
                    };
                    if let Some(Ok(value)) = maybe(&mut rng, cell.get_or_try_init(init)).await {
                        break *value;
                    }
                };
                while maybe(&mut rng, token.cancelled()).await.is_none() {}
                assert!(token.is_cancelled());
                value
            }));
        }
        let first = block_on(shared.0.wait());
        std::thread::sleep(std::time::Duration::from_micros(rng.below(200) as u64));
        assert!(token.cancel());
        for task in tasks {
            assert_eq!(finish(task), *first, "two values");
        }
        runtime.shutdown();
    });
}

//! Timers that wait with a driver owner.
use super::*;
use crate::time::{sleep, Timer};
use std::{pin::Pin, sync::atomic::AtomicBool};
const HOUR: Duration = Duration::from_secs(3600);

/// Sends its number on every wake.
struct Note(mpsc::Sender<usize>, usize);
impl Wake for Note {
    fn wake(self: Arc<Self>) {
        let _ = self.0.send(self.1);
    }
}
fn poll(timer: &mut Timer, waker: &Waker) -> bool {
    Pin::new(timer)
        .poll(&mut Context::from_waker(waker))
        .is_ready()
}
fn count(store: &Store) -> usize {
    // Also check that readers without the lock see the same.
    let mut left = 0;
    let head = store.next();
    assert_eq!(head.is_none(), store.vacant());
    if head.is_some() {
        left = store.len();
    }
    left
}

#[test]
fn a_timer_moves_to_the_thread_that_polls_it() {
    let (first, second) = (owner(), owner());
    let noop = Waker::noop();
    let mut timer = Timer::after(HOUR);
    let store = |own: &LocalExecutor| own.run_until(async { deadlines().unwrap() });
    let (a, b) = (store(&first), store(&second));
    // Timers wait where they are polled, not where they are created.
    assert_eq!((count(&a), count(&b)), (0, 0));
    for _ in 0..3 {
        first.run_until(async {
            assert!(!poll(&mut timer, noop));
            assert!(!poll(&mut timer, noop));
            assert_eq!((count(&a), count(&b)), (1, 0));
            // Another owner, while this one still attends its queue.
            thread::scope(|scope| {
                scope.spawn(|| {
                    owner().run_until(async {
                        let here = deadlines().unwrap();
                        assert!(!poll(&mut timer, noop));
                        assert_eq!((count(&a), count(&here)), (0, 1));
                    });
                    // Then a thread without one.
                    assert!(!poll(&mut timer, noop));
                });
            });
            assert_eq!((count(&a), count(&b)), (0, 0));
            assert!(!poll(&mut timer, noop));
            assert_eq!(count(&a), 1);
        });
        // Leaving wakes the timer and forgets it.
        assert_eq!(count(&a), 0);
        second.run_until(async {
            assert!(!poll(&mut timer, noop));
            assert_eq!((count(&a), count(&b)), (0, 1));
            timer.set_after(HOUR);
            assert_eq!(count(&b), 0);
            assert!(!poll(&mut timer, noop));
            assert_eq!(count(&b), 1);
            // A nested executor hides this owner.
            LocalExecutor::new().run_until(async {
                assert!(deadlines().is_none());
                assert!(!poll(&mut timer, noop));
                assert_eq!(count(&b), 0);
            });
            assert!(!poll(&mut timer, noop));
            assert_eq!(count(&b), 1);
        });
    }
    second.run_until(async { assert!(!poll(&mut timer, noop)) });
    drop(timer);
    assert_eq!((count(&a), count(&b)), (0, 0));
}

#[test]
fn an_owner_fires_in_order_and_never_early() {
    let own = owner();
    let (send, woken) = mpsc::channel();
    let start = Instant::now();
    // Registration order is not deadline order, and some deadlines are equal.
    let delays = [30u64, 10, 20, 10, 30, 1, 20, 10];
    let mut timers = delays.map(|_| Timer::never());
    let mut expected: Vec<_> = (0..delays.len()).collect();
    expected.sort_by_key(|&i| delays[i]);
    let seen = drive(&own, async {
        for (i, timer) in timers.iter_mut().enumerate() {
            // Far enough that none is due before the last is registered.
            timer.set_at(start + Duration::from_millis(1000 + delays[i]));
            let waker = Waker::from(Arc::new(Note(send.clone(), i)));
            assert!(!poll(timer, &waker));
        }
        let mut seen = Vec::new();
        while seen.len() < delays.len() {
            sleep(Duration::from_millis(1)).await;
            while let Ok(i) = woken.try_recv() {
                let due = start + Duration::from_millis(1000 + delays[i]);
                assert!(Instant::now() >= due, "fired early");
                seen.push(i);
            }
        }
        seen
    });
    assert_eq!(seen, expected);
}

#[test]
fn eviction_notifies_readers_before_a_timer_can_block() {
    struct Stop(mpsc::Sender<usize>, std::sync::Mutex<mpsc::Receiver<()>>);
    impl Wake for Stop {
        fn wake(self: Arc<Self>) {
            self.0.send(2).unwrap();
            self.1.lock().unwrap().recv_timeout(LIMIT).unwrap();
        }
    }
    let (events, seen) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let worker = thread::spawn(move || {
        let own = owner();
        let (socket, _peer) = pair();
        let mut read = std::pin::pin!(byte(&socket));
        let mut timer = Timer::after(HOUR);
        own.run_until(async {
            let reader = Waker::from(Arc::new(Note(events.clone(), 1)));
            assert!(read
                .as_mut()
                .poll(&mut Context::from_waker(&reader))
                .is_pending());
            let stop = Waker::from(Arc::new(Stop(events, std::sync::Mutex::new(gate))));
            assert!(!poll(&mut timer, &stop));
        });
    });
    let first = seen.recv_timeout(LIMIT).unwrap();
    release.send(()).unwrap();
    worker.join().unwrap();
    assert_eq!((first, seen.try_recv().unwrap()), (1, 2));
}

#[test]
fn a_timer_survives_an_owner_that_leaves() {
    for unwind in [false, true] {
        let own = owner();
        let (send, woken) = mpsc::channel();
        let waker = Waker::from(Arc::new(Note(send, 0)));
        let mut timer = Timer::after(HOUR);
        let leave = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            own.run_until(async {
                assert!(!poll(&mut timer, &waker));
                assert!(!unwind, "injected");
            })
        }));
        assert_eq!(leave.is_err(), unwind);
        woken.recv_timeout(LIMIT).expect("the owner took the timer");
        timer.set_after(Duration::from_millis(5));
        assert!(!poll(&mut timer, &waker));
        woken.recv_timeout(LIMIT).expect("nobody fires the timer");
        assert!(poll(&mut timer, &waker));
    }
}

#[test]
fn the_reactor_thread_fires_the_timers_of_a_stuck_owner() {
    let own = owner();
    drive(&own, async {
        let store = deadlines().unwrap();
        for _ in 0..3 {
            let (send, woken) = mpsc::channel();
            let mut timers = [5, 1, 3].map(|ms| Timer::after(Duration::from_millis(ms)));
            let mut far = Timer::after(HOUR);
            let mut wait = 0;
            for (i, timer) in timers.iter_mut().enumerate() {
                let waker = Waker::from(Arc::new(Note(send.clone(), i)));
                // On a loaded machine it can be due already.
                wait += usize::from(!poll(timer, &waker));
            }
            assert!(!poll(&mut far, Waker::noop()));
            // Block the owner until all of them have fired.
            for _ in 0..wait {
                let i = woken.recv_timeout(LIMIT).expect("nobody fired it");
                assert!(poll(&mut timers[i], Waker::noop()));
            }
            assert_eq!(count(&store), 1, "only the far timer remains");
        }
    });
}

#[test]
fn a_stuck_owner_with_a_timer_is_noticed() {
    let mut poller = Poller::new(Driver::new().unwrap());
    let watch = Watch::default();
    let parker = poller.parker().clone();
    watch.owners.lock().unwrap().push((parker, 0));
    let attending = attend(Some(&poller));
    watch.check();
    assert!(watch.check().0.is_empty());
    let mut timer = Timer::after(HOUR);
    assert!(!poll(&mut timer, Waker::noop()));
    assert_eq!(watch.check().0.len(), 1);
    // A look counts without a system call.
    thread::sleep(2 * PATIENCE);
    assert!(poller.turn());
    assert!(watch.check().0.is_empty());
    thread::scope(|scope| {
        scope.spawn(move || drop(timer));
    });
    assert!(watch.check().0.is_empty());
    assert!(!poller.turn());
    drop(attending);
}

#[test]
fn a_busy_owner_fires_between_turns() {
    let mut poller = Poller::new(Driver::new().unwrap());
    let _attending = attend(Some(&poller));
    let (send, woken) = mpsc::channel();
    let waker = Waker::from(Arc::new(Note(send, 7)));
    let mut timer = Timer::after(Duration::from_millis(1));
    if !poll(&mut timer, &waker) {
        thread::sleep(Duration::from_millis(2));
        // The watchdog can be first on a loaded machine.
        poller.turn();
        assert_eq!(woken.recv_timeout(LIMIT), Ok(7));
        assert!(poll(&mut timer, &waker));
    }
    assert!(!poller.turn());
}

#[test]
fn a_sleeping_owner_wakes_for_its_deadline_only() {
    let mut poller = Poller::new(Driver::new().unwrap());
    let _attending = attend(Some(&poller));
    let (send, woken) = mpsc::channel();
    let waker = Waker::from(Arc::new(Note(send, 1)));
    let looks = |poller: &Poller| poller.parker().looks.load(Ordering::SeqCst);
    let mut far = Timer::after(HOUR);
    let mut last = Timer::at(farthest());
    assert!(!poll(&mut far, Waker::noop()));
    assert!(!poll(&mut last, Waker::noop()));
    for round in 0..5 {
        let mut near = Timer::after(Duration::from_millis(20));
        assert!(!poll(&mut near, &waker));
        // A cancelled earlier one costs at most one more round.
        let mut gone = Timer::after(Duration::from_millis(10));
        assert!(!poll(&mut gone, &waker));
        if round % 2 == 0 {
            drop(gone);
        } else {
            thread::spawn(move || drop(gone)).join().unwrap();
        }
        let before = looks(&poller);
        while woken.try_recv().is_err() {
            poller.park();
        }
        assert!(poll(&mut near, &waker));
        // The deadline, the cancelled one, a rounded timeout of the kernel
        // and an old expiration.
        let rounds = looks(&poller) - before;
        assert!(rounds <= 6, "{rounds} rounds for one deadline");
    }
}
fn farthest() -> Instant {
    let mut last = Instant::now();
    let mut step = Duration::MAX;
    while !step.is_zero() {
        while let Some(next) = last.checked_add(step) {
            last = next;
        }
        step /= 2;
    }
    last
}

#[test]
fn an_owner_with_only_the_farthest_deadline_can_sleep() {
    let own = owner();
    let mut last = Timer::at(farthest());
    drive(&own, async {
        assert!(!poll(&mut last, Waker::noop()));
        let (mut woken, start) = (false, Instant::now());
        poll_fn(|cx| {
            if std::mem::replace(&mut woken, true) {
                return Poll::Ready(());
            }
            let waker = cx.waker().clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(10));
                waker.wake();
            });
            Poll::Pending
        })
        .await;
        assert!(start.elapsed() >= Duration::from_millis(10));
        assert!(current().is_some(), "the queue failed");
    });
}

#[test]
fn a_failed_queue_still_fires_its_timers() {
    let own = owner();
    drive(&own, async {
        let store = deadlines().unwrap();
        let (send, woken) = mpsc::channel();
        let waker = Waker::from(Arc::new(Note(send, 3)));
        let mut timer = Timer::after(Duration::from_millis(20));
        let early = poll(&mut timer, &waker);
        current().unwrap().fail(rustix::io::Errno::IO);
        assert!(deadlines().is_none());
        // New timers use the thread and wake the owner.
        sleep(Duration::from_millis(5)).await;
        if !early {
            while woken.try_recv().is_err() {
                crate::coop::yield_now().await;
            }
            assert!(poll(&mut timer, &waker));
        }
        assert_eq!(count(&store), 0, "all timers left the failed queue");
    });
    // Asleep in the fallback loop, with nothing else to wake it.
    let mut poller = Poller::new(Driver::new().unwrap());
    let _attending = attend(Some(&poller));
    let (send, woken) = mpsc::channel();
    let mut timer = Timer::after(Duration::from_millis(20));
    assert!(!poll(&mut timer, &Waker::from(Arc::new(Note(send, 4)))));
    current().unwrap().fail(rustix::io::Errno::IO);
    poller.park();
    assert_eq!(woken.try_recv(), Ok(4));
}

#[test]
fn a_kept_timer_does_not_keep_the_queue() {
    let own = owner();
    let mut timer = Timer::after(HOUR);
    let queue = drive(&own, async {
        assert!(!poll(&mut timer, Waker::noop()));
        Arc::downgrade(&current().unwrap())
    });
    drop(own);
    wait_until(|| queue.upgrade().is_none());
    timer.set_after(Duration::ZERO);
    assert!(poll(&mut timer, Waker::noop()));
}

#[test]
fn hostile_wakers_stop_neither_the_owner_nor_other_timers() {
    struct Hostile(Arc<AtomicBool>);
    impl Wake for Hostile {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
            panic!("injected by a waker");
        }
    }
    let own = owner();
    let called = Arc::new(AtomicBool::new(false));
    drive(&own, async {
        let mut bad = Timer::after(Duration::from_millis(5));
        let waker = Waker::from(Arc::new(Hostile(called.clone())));
        let due = poll(&mut bad, &waker);
        sleep(Duration::from_millis(10)).await;
        assert!(due || called.load(Ordering::SeqCst));
        // Leaving wakes this one as well.
        called.store(false, Ordering::SeqCst);
        let mut left = Box::new(Timer::after(HOUR));
        assert!(!poll(&mut left, &waker));
        std::mem::forget(left);
    });
    assert!(called.load(Ordering::SeqCst));
    // A waker whose destructor panics reports to the poll that replaces it.
    struct Drops;
    impl Wake for Drops {
        fn wake(self: Arc<Self>) {
            drop(self)
        }
    }
    impl Drop for Drops {
        fn drop(&mut self) {
            panic!("injected by a destructor");
        }
    }
    drive(&own, async {
        let mut timer = Timer::after(HOUR);
        let store = deadlines().unwrap();
        let others = count(&store);
        assert!(!poll(&mut timer, &Waker::from(Arc::new(Drops))));
        let moved = thread::scope(|scope| {
            let timer = &mut timer;
            let task = move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    poll(timer, Waker::noop())
                }))
            };
            scope.spawn(task).join().unwrap()
        });
        assert!(moved.is_err());
        // The move itself is complete.
        assert_eq!(count(&store), others);
        assert!(!poll(&mut timer, Waker::noop()));
        assert_eq!(count(&store), others + 1);
    });
}

#[test]
fn a_migrating_timer_cannot_replace_a_peer_with_an_equal_local_key() {
    let (send, woken) = mpsc::channel();
    let note = |id| Waker::from(Arc::new(Note(send.clone(), id)));
    let due = Instant::now() + HOUR;
    owner().run_until(async {
        let mut moving = Timer::at(due);
        assert!(!poll(&mut moving, &note(0)));
        let origin = deadlines().unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut peer = Timer::at(due);
                owner().run_until(async {
                    let target = deadlines().unwrap();
                    // Each owner's first stamp names a different timer.
                    assert!(!poll(&mut peer, &note(1)));
                    assert!(!poll(&mut moving, &note(2)));
                    assert_eq!((count(&origin), count(&target)), (0, 2));
                    drop(moving);
                    assert_eq!(count(&target), 1);
                });
            });
        });
        assert_eq!(count(&origin), 0);
    });
    // Leaving must wake the original peer and nobody else.
    assert_eq!(woken.recv_timeout(LIMIT), Ok(1));
    assert!(woken.try_recv().is_err());
}

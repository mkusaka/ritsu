use super::*;
use crate::{
    io::{Async, IoDriver, PollState},
    time::timeout,
    LocalExecutor,
};
#[cfg(not(miri))]
#[path = "removal_tests.rs"]
mod removal;
#[path = "deadline_tests.rs"]
mod timers;
use std::{
    future::{poll_fn, Future},
    io::{Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    sync::mpsc,
    task::{Context, Poll, Wake, Waker},
    thread,
};
const LIMIT: Duration = Duration::from_secs(60);

fn pair() -> (Async<UnixStream>, UnixStream) {
    let (a, b) = UnixStream::pair().unwrap();
    (Async::new(a).unwrap(), b)
}
fn owner() -> LocalExecutor {
    let owner = LocalExecutor::with_io_driver(IoDriver::Worker);
    assert!(owner.polls_io());
    owner
}
fn drive<T>(owner: &LocalExecutor, future: impl Future<Output = T>) -> T {
    owner
        .run_until(timeout(LIMIT, future))
        .expect("lost a wake")
}
async fn byte(fd: &Async<UnixStream>) -> u8 {
    let mut byte = [0];
    fd.read_with(|mut s| s.read_exact(&mut byte)).await.unwrap();
    byte[0]
}
fn place<T: AsFd>(fd: &Async<T>) -> usize {
    fd.home().place.load(Ordering::SeqCst)
}
/// Poll once, so that the wait is subscribed.
async fn start<F: Future + Unpin>(future: &mut F) {
    poll_fn(|cx| {
        assert!(std::pin::Pin::new(&mut *future).poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
}
fn wait_until(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + LIMIT;
    while !done() {
        assert!(Instant::now() < end, "condition never held");
        thread::sleep(Duration::from_millis(1));
    }
}
/// A separate reactor thread, so that other tests cannot disturb it.
struct Private(Arc<Reactor>, Option<thread::JoinHandle<()>>);
impl Private {
    fn new() -> Self {
        let shared = Reactor::create().unwrap();
        shared.enable_interrupt().unwrap();
        let worker = shared.clone();
        Self(shared, Some(thread::spawn(move || worker.run())))
    }
    fn driver(&self) -> Driver {
        let mut driver = Driver::new().unwrap();
        self.0
            .watch
            .owners
            .lock()
            .unwrap()
            .push((driver.parker.clone(), 0));
        let mut owners = driver.shared.watch.owners.lock().unwrap();
        owners.retain(|(owner, _)| !Arc::ptr_eq(owner, &driver.parker));
        drop(owners);
        driver.shared = self.0.clone();
        driver
    }
    fn resting(&self) -> bool {
        self.0.watch.rest.announced()
    }
}
impl Drop for Private {
    fn drop(&mut self) {
        self.0.stop().unwrap();
        self.1.take().unwrap().join().unwrap();
    }
}

#[test]
fn a_socket_follows_its_task_once_and_then_stays_with_the_thread() {
    let (a, mut b) = pair();
    assert_eq!(place(&a), SHARED);
    let first = owner();
    let second = owner();
    b.write_all(b"1").unwrap();
    // A read that never waits does not move the socket.
    assert_eq!(drive(&first, byte(&a)), b'1');
    assert_eq!(place(&a), SHARED);
    let mut homes = Vec::new();
    for owner in [&first, &first, &second, &first] {
        drive(owner, async {
            let mut read = Box::pin(byte(&a));
            start(&mut read).await;
            homes.push(place(&a));
            b.write_all(b"2").unwrap();
            assert_eq!(read.await, b'2');
        });
    }
    assert!(homes[0] > SETTLED);
    assert_eq!(homes, [homes[0], homes[0], SETTLED, SETTLED]);
}

#[test]
fn data_before_idle_repoll_reaches_the_replacement_waker() {
    drive(&owner(), async {
        let (a, mut peer) = pair();
        let mut state = PollState::new();
        let mut buf = [0];
        let mut first = Context::from_waker(Waker::noop());
        assert!(a
            .poll_stream_read(&mut state, &mut first, |mut fd| fd.read(&mut buf))
            .is_pending());
        // Data is available before the owner gets back to dispatching events.
        peer.write_all(b"x").unwrap();
        let n = poll_fn(|cx| a.poll_stream_read(&mut state, cx, |mut fd| fd.read(&mut buf)))
            .await
            .unwrap();
        assert_eq!((n, buf), (1, *b"x"));
    });
}

#[test]
fn drained_stream_follows_a_foreign_poll() {
    let first = owner();
    let second = owner();
    let (a, mut peer) = drive(&first, async { pair() });
    let mut state = PollState::new();
    let mut cx = Context::from_waker(Waker::noop());
    drive(&first, async {
        assert!(matches!(
            a.poll_epoll_stream(&mut state, &mut cx, 8, |_| Ok(1)),
            Poll::Ready(Ok(1))
        ));
        assert!(a
            .poll_epoll_stream(&mut state, &mut cx, 8, |_| panic!("empty receive"))
            .is_pending());
        let old = place(&a);
        drive(&second, async {
            assert!(a
                .poll_epoll_stream(&mut state, &mut cx, 8, |_| panic!("idle receive"))
                .is_pending());
            assert_ne!(place(&a), old);
            peer.write_all(b"x").unwrap();
            // kqueue does not publish to the Linux latch.
            #[cfg(target_os = "macos")]
            a.interest().report_read(false);
            let n =
                poll_fn(|cx| a.poll_epoll_stream(&mut state, cx, 8, |mut fd| fd.read(&mut [0; 8])))
                    .await
                    .unwrap();
            assert_eq!(n, 1);
        });
    });
}

#[test]
fn idle_stream_ticket_follows_a_foreign_poll() {
    let (a, _peer) = pair();
    let first = owner();
    let second = owner();
    let mut state = PollState::new();
    let mut cx = Context::from_waker(Waker::noop());
    drive(&first, async {
        assert!(a
            .poll_stream_read(&mut state, &mut cx, |mut fd| fd.read(&mut [0]))
            .is_pending());
        assert!(place(&a) > SETTLED);
        // Exiting the first owner would notify its listeners.
        drive(&second, async {
            let result: Poll<io::Result<()>> =
                a.poll_stream_read(&mut state, &mut cx, |_| panic!("idle read"));
            assert!(result.is_pending());
            assert_eq!(place(&a), SETTLED);
        });
    });
}

#[test]
fn sockets_created_by_an_owner_leave_with_the_first_foreign_wait() {
    let own = owner();
    let (a, mut b) = drive(&own, async { pair() });
    assert!(place(&a) > SETTLED);
    drop(own);
    let plain = LocalExecutor::new();
    drive(&plain, async {
        let mut read = Box::pin(byte(&a));
        start(&mut read).await;
        assert_eq!(place(&a), SETTLED);
        b.write_all(b"x").unwrap();
        assert_eq!(read.await, b'x');
    });
}

#[test]
fn a_nested_executor_hides_the_outer_driver() {
    let own = owner();
    drive(&own, async {
        let (a, mut b) = pair();
        LocalExecutor::new().run_until(async {
            assert!(current().is_none());
            let mut read = Box::pin(byte(&a));
            start(&mut read).await;
            assert_eq!(place(&a), SETTLED);
            b.write_all(b"n").unwrap();
            assert_eq!(read.await, b'n');
        });
        assert!(current().is_some());
    });
    assert!(current().is_none());
}

#[test]
fn owner_is_quiet_before_eviction_callbacks() {
    struct Check(Arc<Parker>, mpsc::Sender<bool>);
    impl Wake for Check {
        fn wake(self: Arc<Self>) {
            let _ = self.1.send(self.0.attended.load(Ordering::SeqCst));
        }
    }
    let poller = Poller::new(Driver::new().unwrap());
    let attending = attend(Some(&poller));
    let (a, _b) = pair();
    let (send, received) = mpsc::channel();
    let waker = Waker::from(Arc::new(Check(poller.parker().clone(), send)));
    let mut read = std::pin::pin!(byte(&a));
    assert!(read
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(attending);
    assert!(!received.recv_timeout(LIMIT).unwrap());
}

#[test]
fn a_wait_started_on_an_owner_survives_its_exit() {
    struct Signal(mpsc::Sender<()>);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            let _ = self.0.send(());
        }
    }
    for unwind in [false, true] {
        let own = owner();
        let (send, woken) = mpsc::channel();
        let waker = Waker::from(Arc::new(Signal(send)));
        let mut cx = Context::from_waker(&waker);
        let (a, mut b) = pair();
        let mut read = Box::pin(byte(&a));
        let mut state = PollState::new();
        let leave = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            own.run_until(async {
                assert!(read.as_mut().poll(&mut cx).is_pending());
                assert!(a.poll_read_with(&mut state, &mut cx, blocked).is_pending());
                assert!(place(&a) > SETTLED);
                assert!(!unwind, "injected");
            })
        }));
        assert_eq!(leave.is_err(), unwind);
        // Leaving notifies the waits. The next polls move the socket.
        woken.recv_timeout(LIMIT).unwrap();
        assert!(read.as_mut().poll(&mut cx).is_pending());
        assert!(a.poll_read_with(&mut state, &mut cx, blocked).is_pending());
        assert_eq!(place(&a), SETTLED);
        while woken.try_recv().is_ok() {}
        b.write_all(b"s").unwrap();
        let end = Instant::now() + LIMIT;
        loop {
            woken.recv_timeout(LIMIT).unwrap();
            if let Poll::Ready(value) = read.as_mut().poll(&mut cx) {
                assert_eq!(value, b's');
                break;
            }
            assert!(Instant::now() < end);
        }
    }
    fn blocked(_: &UnixStream) -> io::Result<()> {
        Err(io::ErrorKind::WouldBlock.into())
    }
}

#[test]
fn a_failed_move_is_reported_and_keeps_the_old_registration() {
    let own = owner();
    let (a, mut b) = UnixStream::pair().unwrap();
    a.set_nonblocking(true).unwrap();
    let first = Async::new(&a).unwrap();
    drive(&own, async {
        // The same descriptor already belongs to another wrapper here.
        let second = Async::new(&a).unwrap();
        let read = first.read_with(|s| (&**s).read(&mut [0])).await;
        assert_eq!(read.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(place(&first), SHARED);
        drop(second);
        let mut wait = Box::pin(first.readable());
        start(&mut wait).await;
        assert!(place(&first) > SETTLED);
        b.write_all(b"m").unwrap();
        wait.await.unwrap();
    });
}

#[test]
fn moving_keeps_waits_of_other_threads() {
    // One direction waits on its owner while the other moves the socket.
    for _ in 0..200 {
        let (a, b) = UnixStream::pair().unwrap();
        let a = Arc::new(Async::new(a).unwrap());
        let (ready, go) = mpsc::channel();
        let read = {
            let a = a.clone();
            thread::spawn(move || {
                drive(&owner(), async {
                    let mut read = Box::pin(byte(&a));
                    start(&mut read).await;
                    ready.send(()).unwrap();
                    assert_eq!(read.await, b'r');
                });
            })
        };
        go.recv_timeout(LIMIT).unwrap();
        let mover = owner();
        let sent = drive(&mover, async {
            let mut peek = Box::pin(a.readable());
            let early = poll_fn(|cx| Poll::Ready(peek.as_mut().poll(cx).is_ready())).await;
            assert!(!early);
            assert_eq!(place(&a), SETTLED);
            (&b).write_all(b"r")
        });
        // The mover leaves at once and must not take the reader's event along.
        drop(mover);
        sent.unwrap();
        read.join().unwrap();
    }
}

#[test]
fn the_reactor_thread_relieves_a_stuck_owner() {
    let own = owner();
    drive(&own, async {
        for round in 0..3u8 {
            let (a, mut b) = pair();
            let mut read = std::pin::pin!(byte(&a));
            let (send, woken) = mpsc::channel::<()>();
            struct Signal(mpsc::Sender<()>);
            impl Wake for Signal {
                fn wake(self: Arc<Self>) {
                    let _ = self.0.send(());
                }
            }
            let waker = Waker::from(Arc::new(Signal(send)));
            let mut cx = Context::from_waker(&waker);
            assert!(read.as_mut().poll(&mut cx).is_pending());
            assert!(place(&a) > SETTLED);
            b.write_all(&[round]).unwrap();
            // Block the owner on the event, as a foreign executor would.
            loop {
                woken.recv_timeout(LIMIT).expect("nobody polled");
                if let Poll::Ready(value) = read.as_mut().poll(&mut cx) {
                    assert_eq!(value, round);
                    break;
                }
            }
            // A remote wake whose interrupt the relief may take.
            let mut first = true;
            poll_fn(|cx| {
                if !std::mem::take(&mut first) {
                    return Poll::Ready(());
                }
                let waker = cx.waker().clone();
                thread::spawn(move || waker.wake());
                Poll::Pending
            })
            .await;
        }
    });
}

#[test]
fn relief_returns_the_interrupt_of_an_owner() {
    let driver = Driver::new().unwrap();
    driver.queue.interrupt();
    let mut events = Events::with_capacity(4);
    driver.queue.relieve(&mut events);
    driver.queue.wait(&mut events, Some(LIMIT)).unwrap();
    assert!(driver.queue.dispatch(&mut events));
}

#[test]
fn the_watchdog_rests_only_while_all_owners_are_quiet() {
    let watchdog = Private::new();
    wait_until(|| watchdog.resting());
    let driver = watchdog.driver();
    // A driver that nobody attends does not count.
    assert!(watchdog.resting());
    let (send, parked) = mpsc::channel();
    let (stop, stopped) = mpsc::channel::<()>();
    let owner = thread::spawn(move || {
        let mut poller = Poller::new(driver);
        send.send(poller.parker().clone()).unwrap();
        let _attending = attend(Some(&poller));
        // Awake without a look at the queue.
        stopped.recv_timeout(LIMIT).unwrap();
        while stopped.try_recv().is_err() {
            poller.park();
        }
    });
    let parker = parked.recv_timeout(LIMIT).unwrap();
    wait_until(|| parker.attended.load(Ordering::SeqCst) && !watchdog.resting());
    for _ in 0..20 {
        assert!(!watchdog.resting(), "rested beside a busy owner");
        thread::sleep(Duration::from_millis(1));
    }
    stop.send(()).unwrap();
    wait_until(|| parker.token.parked() && watchdog.resting());
    // A wake ends the rest, and then it comes back.
    for _ in 0..3 {
        let looks = parker.looks.load(Ordering::SeqCst);
        parker.unpark();
        wait_until(|| parker.looks.load(Ordering::SeqCst) > looks);
        // The count rises before the rest ends. A wake of an owner that is awake adds no look.
        wait_until(|| parker.token.parked() && watchdog.resting());
    }
    stop.send(()).unwrap();
    parker.unpark();
    owner.join().unwrap();
    wait_until(|| watchdog.resting());
}

#[test]
fn a_failed_private_queue_reports_errors_and_still_wakes_its_owner() {
    let own = owner();
    let error = rustix::io::Errno::IO;
    drive(&own, async {
        let (a, _b) = pair();
        let mut read = Box::pin(a.readable());
        start(&mut read).await;
        current().unwrap().fail(error);
        let failed = read.await.unwrap_err();
        assert_eq!(failed.raw_os_error(), Some(error.raw_os_error()));
        // New sockets use the reactor thread.
        let (c, mut d) = pair();
        assert_eq!(place(&c), SHARED);
        let mut read = Box::pin(byte(&c));
        start(&mut read).await;
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(5));
            d.write_all(b"f").unwrap();
        });
        assert_eq!(read.await, b'f');
    });
}

#[test]
fn an_escaped_waker_does_not_keep_the_queue() {
    let own = owner();
    let (queue, waker) = drive(&own, async {
        let queue = Arc::downgrade(&current().unwrap());
        poll_fn(|cx| Poll::Ready((queue.clone(), cx.waker().clone()))).await
    });
    assert!(queue.upgrade().is_some());
    drop(own);
    // The watchdog can hold it for a moment.
    wait_until(|| queue.upgrade().is_none());
    waker.wake();
}

#[test]
fn descriptor_callbacks_run_outside_every_lock() {
    // Uses the current queue and the shared one, so a held lock blocks it.
    struct Probe(UnixStream);
    impl AsFd for Probe {
        fn as_fd(&self) -> BorrowedFd<'_> {
            drop(pair());
            let here = CURRENT.take();
            drop(pair());
            CURRENT.set(here);
            self.0.as_fd()
        }
    }
    let (send, done) = mpsc::channel();
    let worker = thread::spawn(move || {
        let (a, mut b) = UnixStream::pair().unwrap();
        // Register, move twice and deregister.
        let probe = Async::new(Probe(a)).unwrap();
        let mut homes = Vec::new();
        for owner in [owner(), owner()] {
            drive(&owner, async {
                let mut read = Box::pin(probe.readable());
                start(&mut read).await;
                homes.push(probe.home().place.load(Ordering::SeqCst));
                b.write_all(b"p").unwrap();
                read.await.unwrap();
            });
            (&probe.get_ref().0).read_exact(&mut [0]).unwrap();
        }
        assert!(homes[0] > SETTLED && homes[1] == SETTLED);
        drop(probe);
        send.send(()).unwrap();
    });
    let finished = done.recv_timeout(LIMIT);
    assert!(
        finished.is_ok(),
        "as_fd ran under a lock, or a check failed"
    );
    worker.join().unwrap();
}

// Only kqueue identifies a registration by its number.
#[cfg(target_os = "macos")]
#[test]
fn a_leaked_borrow_releases_its_number_in_every_queue() {
    use std::os::fd::{AsRawFd, OwnedFd};
    // Leak it where it was created, or after a move to the owner.
    for moved in [false, true] {
        let own = owner();
        let (a, _b) = UnixStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        let raw = a.as_raw_fd();
        drive(&own, async {
            let here = CURRENT.take();
            if !moved {
                CURRENT.set(here.clone());
            }
            let first = Async::new(&a).unwrap();
            CURRENT.set(here);
            start(&mut Box::pin(first.readable())).await;
            assert!(place(&first) > SETTLED);
            // Still open, so the number is taken in this queue.
            let error = Async::new(&a).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            std::mem::forget(first);
        });
        let (c, mut d) = UnixStream::pair().unwrap();
        let mut slot = OwnedFd::from(a);
        rustix::io::dup2(&c, &mut slot).unwrap();
        assert_eq!(slot.as_raw_fd(), raw);
        let next = Async::new(UnixStream::from(slot)).unwrap();
        // The move back into the queue of the leaked wrapper evicts it.
        drive(&own, async {
            let mut read = Box::pin(byte(&next));
            start(&mut read).await;
            assert!(place(&next) > SETTLED);
            d.write_all(b"l").unwrap();
            assert_eq!(read.await, b'l');
        });
    }
}

#[cfg(target_os = "macos")]
#[test]
fn an_evicted_wrapper_cannot_remove_the_next_owner() {
    use std::os::fd::{AsRawFd, OwnedFd};
    let own = owner();
    drive(&own, async {
        let (a, _b) = UnixStream::pair().unwrap();
        let (c, mut d) = UnixStream::pair().unwrap();
        let queue = current().unwrap();
        let interest = Arc::new(Interest::default());
        a.set_nonblocking(true).unwrap();
        let old = queue.insert(a.as_fd(), &interest).unwrap();
        let raw = a.as_raw_fd();
        let mut slot = OwnedFd::from(a);
        rustix::io::dup2(&c, &mut slot).unwrap();
        assert_eq!(slot.as_raw_fd(), raw);
        let next = Async::new(UnixStream::from(slot)).unwrap();
        // The late drop of the evicted registration.
        queue.remove(c.as_fd(), old);
        assert_eq!(
            Async::new(next.get_ref()).err().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        let mut read = Box::pin(byte(&next));
        start(&mut read).await;
        d.write_all(b"k").unwrap();
        assert_eq!(read.await, b'k');
    });
}

#[test]
fn failed_fallback_keeps_the_private_wait_and_allows_a_retry() {
    let first = owner();
    let other = owner();
    let (a, mut b) = UnixStream::pair().unwrap();
    let fd = Async::new(&a).unwrap();
    let mut wait = Box::pin(fd.readable());
    drive(&first, start(&mut wait));
    let private = place(&fd);
    assert!(private > SETTLED);

    // The first move freed the shared registration. Occupy it while the
    // second owner tries to settle the socket back on the reactor thread.
    let alias = Async::new(&a).unwrap();
    let error = drive(&other, fd.readable()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(place(&fd), private);
    drop(alias);

    let mut retry = Box::pin(fd.readable());
    drive(&other, start(&mut retry));
    assert_eq!(place(&fd), SETTLED);
    b.write_all(b"x").unwrap();
    drive(&first, wait).unwrap();
    drive(&other, retry).unwrap();
    assert_eq!(place(&fd), SETTLED);
}

#[test]
fn turns_look_only_while_a_socket_is_registered() {
    let mut poller = Poller::new(Driver::new().unwrap());
    let attending = attend(Some(&poller));
    let looks = |poller: &Poller| poller.parker().looks.load(Ordering::SeqCst);
    let long = || thread::sleep(2 * PATIENCE);
    // An interrupt alone is no reason to look. It ends the next park.
    poller.parker().queue.upgrade().unwrap().interrupt();
    let before = looks(&poller);
    for _ in 0..3 * usize::from(TURNS) {
        assert!(!poller.turn());
    }
    long();
    assert!(!poller.turn());
    assert_eq!(looks(&poller), before);
    // The turn of the first registration ends with a look.
    let (a, _b) = pair();
    assert!(poller.turn());
    long();
    assert!(poller.turn());
    // A socket removed by another thread, beside one that stays.
    let (c, _d) = pair();
    thread::spawn(move || drop(a)).join().unwrap();
    long();
    assert!(poller.turn());
    thread::spawn(move || drop(c)).join().unwrap();
    long();
    assert!(!poller.turn());
    // One that moves in counts as well, and one that moves out does not.
    let here = CURRENT.take();
    let (e, _f) = pair();
    CURRENT.set(here);
    assert!(!poller.turn());
    let mut cx = Context::from_waker(Waker::noop());
    let mut wait = Box::pin(e.readable());
    assert!(wait.as_mut().poll(&mut cx).is_pending());
    assert!(place(&e) > SETTLED);
    long();
    assert!(poller.turn());
    drop(wait);
    drop((e, attending));
    assert!(!poller.turn());
}

#[test]
fn only_a_sleep_with_sockets_or_timers_takes_an_interrupt() {
    // Wakes the owner from a sleep and tells whether that needed its queue.
    let in_queue = |poller: &mut Poller| {
        let parker = poller.parker().clone();
        let queue = parker.queue.upgrade().unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                wait_until(|| parker.token.parked());
                done.store(true, Ordering::SeqCst);
                parker.unpark();
            });
            while !done.load(Ordering::SeqCst) {
                poller.park();
            }
        });
        let mut events = Events::with_capacity(4);
        queue.wait(&mut events, Some(Duration::ZERO)).unwrap();
        let left = queue.dispatch(&mut events);
        assert!(!left || !parker.plain.chosen(), "a useless system call");
        !parker.plain.chosen()
    };
    let mut poller = Poller::new(Driver::new().unwrap());
    let _attending = attend(Some(&poller));
    for _ in 0..3 {
        assert!(!in_queue(&mut poller));
        let (a, _b) = pair();
        assert!(in_queue(&mut poller));
        drop(a);
        assert!(!in_queue(&mut poller));
        let mut timer = std::pin::pin!(crate::time::Timer::after(LIMIT));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(timer.as_mut().poll(&mut cx).is_pending());
        assert!(in_queue(&mut poller));
    }
}

#[test]
fn a_stuck_owner_without_sockets_is_left_alone() {
    let mut poller = Poller::new(Driver::new().unwrap());
    let watch = Watch::default();
    let parker = poller.parker().clone();
    watch.owners.lock().unwrap().push((parker, 0));
    let _attending = attend(Some(&poller));
    assert!(watch.check().1);
    let (stuck, active) = watch.check();
    assert!(stuck.is_empty() && active);
    let (_a, _b) = pair();
    assert_eq!(watch.check().0.len(), 1);
    poller.serve(false);
    assert!(watch.check().0.is_empty());
}

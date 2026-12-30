use ritsu::{
    channel::{self, broadcast, mpsc, oneshot, priority, rendezvous, watch},
    sim::Clock,
    stream::{self, Lagged, Stream},
    time::{Elapsed, Interval},
    LocalExecutor,
};
use std::{
    cell::{Cell, RefCell},
    future::{pending, ready, Future},
    num::{NonZeroU64, NonZeroUsize},
    pin::{pin, Pin},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

fn run<F: Future>(future: F) -> F::Output {
    LocalExecutor::new().run_until(future)
}
fn size(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap()
}
/// Start waiting for an element, then abandon the wait.
fn cancel_next<S: Stream + Unpin>(stream: &mut S) {
    let mut next = pin!(stream.next());
    let mut cx = Context::from_waker(Waker::noop());
    assert!(next.as_mut().poll(&mut cx).is_pending());
}

struct Note(Rc<RefCell<Vec<usize>>>, usize);
impl Drop for Note {
    fn drop(&mut self) {
        self.0.borrow_mut().push(self.1);
    }
}

#[test]
fn sequential_combinators() {
    run(async {
        let items = stream::iter(0..10)
            .filter(|x| x % 2 == 1)
            .map(|x| x * 10)
            .then(|x| async move {
                ritsu::coop::yield_now().await;
                x + 1
            })
            .take(4)
            .chunks(size(3));
        assert_eq!(items.collect().await, [vec![11, 31, 51], vec![71]]);
        let mut one = stream::iter([1, 2]).take(1);
        assert_eq!(one.next().await, Some(1));
        assert_eq!(one.next().await, None);
        let mut boxed: Box<dyn Stream<Item = i32> + Unpin> = Box::new(stream::iter([1]));
        assert_eq!(boxed.next().await, Some(1));
    });
}

#[test]
fn abandoned_waits_keep_progress() {
    let (tx, rx) = mpsc::bounded(4);
    let mut chunks = Box::pin(stream::from_single_receiver(rx).chunks(size(2)));
    tx.try_send(1).unwrap();
    cancel_next(&mut chunks);
    tx.try_send(2).unwrap();
    assert_eq!(run(chunks.next()), Some(vec![1, 2]));
    tx.try_send(3).unwrap();
    drop(tx);
    assert_eq!(run(chunks.next()), Some(vec![3]));
    assert_eq!(run(chunks.next()), None);

    let (tx, rx) = oneshot::channel();
    let mut replies = Box::pin(stream::iter([rx]).then(|rx| rx));
    cancel_next(&mut replies);
    tx.send(5).unwrap();
    assert_eq!(run(replies.next()), Some(Ok(5)));
}

#[test]
fn ready_sources_yield_to_peers() {
    let ex = LocalExecutor::new();
    let stop = Rc::new(Cell::new(false));
    let seen = stop.clone();
    // Without a budget this filter would never return to the executor.
    let endless = ex.spawn_local(async move {
        let done = stream::poll_fn(|_| Poll::Ready(Some(seen.get()))).filter(|stop| *stop);
        pin!(done).next().await
    });
    let peer = ex.spawn_local(async move { stop.set(true) });
    assert_eq!(ex.run_until(endless), Ok(Some(true)));
    ex.run_until(peer).unwrap();
}

#[test]
fn buffers_bound_work_and_order() {
    run(async {
        let (live, peak) = (Cell::new(0), Cell::new(0));
        let work = |n: usize| {
            live.set(live.get() + 1);
            peak.set(peak.get().max(live.get()));
            let live = &live;
            async move {
                for _ in 0..n {
                    ritsu::coop::yield_now().await;
                }
                live.set(live.get() - 1);
                n
            }
        };
        let input = [6, 0, 3, 1, 2];
        let mut done = stream::iter(input)
            .map(work)
            .buffer_unordered(size(2))
            .collect()
            .await;
        assert_eq!(done[0], 0, "a slow first element does not block later ones");
        assert_eq!(peak.get(), 2);
        done.sort_unstable();
        assert_eq!(done, [0, 1, 2, 3, 6]);
        peak.set(0);
        let ordered = stream::iter(input).map(work).buffered(size(3));
        assert_eq!(ordered.collect().await, input);
        assert_eq!(peak.get(), 3);
        peak.set(0);
        let sum = Cell::new(0);
        stream::iter(input)
            .for_each_concurrent(size(2), |n| {
                let job = work(n);
                let sum = &sum;
                async move {
                    let n = job.await;
                    sum.set(sum.get() + n);
                }
            })
            .await;
        assert_eq!((sum.get(), peak.get()), (12, 2));
    });
}

#[test]
fn dropping_a_buffer_drops_admitted_work() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut admitted = 0;
    let work = |id| {
        admitted += 1;
        let note = Note(log.clone(), id);
        async move {
            pending::<()>().await;
            drop(note);
        }
    };
    {
        let mut all = std::pin::pin!(stream::iter(0..10).for_each_concurrent(size(3), work));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(all.as_mut().poll(&mut cx).is_pending());
        assert!(log.borrow().is_empty());
    }
    assert_eq!(admitted, 3);
    assert_eq!(*log.borrow(), [0, 1, 2]);
}

#[test]
fn a_pending_source_does_not_end_a_buffer() {
    let (tx, rx) = channel::unbounded();
    let mut buffer = Box::pin(stream::from_receiver(rx).buffer_unordered(size(2)));
    cancel_next(&mut buffer);
    tx.try_send(ready(1)).unwrap();
    assert_eq!(run(buffer.next()), Some(1));
    drop(tx);
    assert_eq!(run(buffer.next()), None);
}

#[test]
fn timeouts_restart_per_item() {
    let clock = Clock::default();
    let (tx, rx) = mpsc::unbounded();
    let limit = Duration::from_nanos(10);
    let source = stream::from_single_receiver(rx);
    let mut items = Box::pin(source.timeout_with(clock.clone(), limit));
    clock.advance(50); // The wait has not started.
    cancel_next(&mut items);
    clock.advance(9);
    cancel_next(&mut items);
    clock.advance(1);
    assert_eq!(run(items.next()), Some(Err(Elapsed)));
    cancel_next(&mut items);
    clock.advance(10);
    tx.try_send(1).unwrap();
    assert_eq!(run(items.next()), Some(Ok(1)), "the element wins a tie");
    cancel_next(&mut items);
    clock.advance(9);
    cancel_next(&mut items);
    drop(tx);
    assert_eq!(run(items.next()), None);
    let mut never = pin!(stream::poll_fn(|_| Poll::<Option<()>>::Pending).timeout(limit));
    assert_eq!(run(never.next()), Some(Err(Elapsed)));
    // Miri reports a timer thread that outlives the process.
    ritsu::internal::shutdown_idle_timer().unwrap();
}

#[test]
fn a_ready_element_wins_against_its_timeout_without_budget() {
    run(async {
        let (tx, rx) = mpsc::unbounded();
        let source = stream::from_single_receiver(rx);
        let mut items = pin!(source.timeout_with(Clock::default(), Duration::ZERO));
        tx.try_send(1).unwrap();
        for _ in 0..ritsu::coop::DEFAULT_BUDGET {
            ritsu::coop::checkpoint().await;
        }
        assert_eq!(items.next().await, Some(Ok(1)));
        // The extra turn is the only one, also beside a future that leaves no budget.
        let busy = async {
            for _ in 0..100 * ritsu::coop::DEFAULT_BUDGET {
                ritsu::coop::checkpoint().await;
            }
            None
        };
        let next = ritsu::future::race(busy, items.next()).await;
        assert_eq!(next, Some(Err(Elapsed)));
    });
}

#[test]
fn an_elapsed_stream_timeout_does_not_hold_a_source_receive() {
    let (tx, rx) = rendezvous::channel();
    let clock = Clock::default();
    let source = stream::from_rendezvous(rx.clone());
    let mut timed = Box::pin(source.timeout_with(clock.clone(), Duration::from_nanos(1)));
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    let mut cx = Context::from_waker(&waker);
    let mut peer = pin!(rx.recv());
    {
        let mut next = pin!(timed.next());
        let mut quiet = Context::from_waker(Waker::noop());
        assert!(next.as_mut().poll(&mut quiet).is_pending());
        assert!(peer.as_mut().poll(&mut cx).is_pending());
        clock.advance(1);
        assert_eq!(
            next.as_mut().poll(&mut quiet),
            Poll::Ready(Some(Err(Elapsed)))
        );
    }
    let mut send = pin!(tx.send(1));
    let mut quiet = Context::from_waker(Waker::noop());
    assert!(send.as_mut().poll(&mut quiet).is_pending());
    assert!(woken.0.load(Ordering::SeqCst));
    assert_eq!(peer.as_mut().poll(&mut cx), Poll::Ready(Ok(1)));
    assert_eq!(send.as_mut().poll(&mut quiet), Poll::Ready(Ok(())));
}

#[test]
fn channel_adapters() {
    run(async {
        let (tx, rx) = priority::bounded(4);
        tx.try_send(1, "low").unwrap();
        tx.try_send(9, "high").unwrap();
        drop(tx);
        let mut all = stream::from_priority(rx).collect().await;
        all.sort_unstable();
        assert_eq!(all, [(1, "low"), (9, "high")]);

        let (tx, rx) = rendezvous::channel();
        let (sent, got) = ritsu::join!(
            async move { tx.send(1).await },
            stream::from_rendezvous(rx).collect(),
        );
        assert!(sent.is_ok());
        assert_eq!(got, [1]);

        let (tx, rx) = broadcast::channel(2);
        for i in 0..5 {
            tx.send(i).unwrap();
        }
        drop(tx);
        assert_eq!(
            stream::from_broadcast(rx).collect().await,
            [Err(Lagged(3)), Ok(Arc::new(3)), Ok(Arc::new(4))]
        );

        let (tx, rx) = watch::channel(0);
        tx.send(1).unwrap();
        tx.send(2).unwrap();
        drop(tx);
        let snapshots = stream::from_watch(rx).collect().await;
        assert_eq!(snapshots.last(), Some(&Arc::new(2)));
    });
}

#[derive(Default)]
struct Woken(AtomicBool);
impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
fn an_abandoned_next_leaves_the_line() {
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    // Both the bare adapter and one below other combinators.
    for nested in [false, true] {
        let (tx, rx) = channel::unbounded();
        let source = stream::from_receiver(rx.clone());
        let mut idle: Pin<Box<dyn Stream<Item = i32>>> = if nested {
            let jobs = source.map(ready).buffer_unordered(size(2));
            Box::pin(jobs.filter(|_| true).chunks(size(1)).map(|v| v[0]))
        } else {
            Box::pin(source)
        };
        cancel_next(&mut idle);
        let mut peer = std::pin::pin!(rx.recv());
        let mut cx = Context::from_waker(&waker);
        assert!(peer.as_mut().poll(&mut cx).is_pending());
        tx.try_send(1).unwrap();
        assert!(woken.0.swap(false, Ordering::SeqCst), "nested {nested}");
        assert_eq!(peer.as_mut().poll(&mut cx), Poll::Ready(Ok(1)));
        // The idle stream still works, and ends with the channel.
        tx.try_send(2).unwrap();
        assert_eq!(run(idle.next()), Some(2));
        cancel_next(&mut idle);
        assert!(tx.close());
        assert_eq!(run(idle.next()), None);
        idle.as_mut().release();
        assert_eq!(run(idle.next()), None);
    }
}

#[test]
fn a_ready_unordered_output_does_not_hold_a_source_receive() {
    check_ready_buffer(false);
}

#[test]
fn a_ready_ordered_output_does_not_hold_a_source_receive() {
    check_ready_buffer(true);
}

fn check_ready_buffer(ordered: bool) {
    let (tx, rx) = channel::unbounded();
    tx.try_send(ready(1)).unwrap();
    let source = stream::from_receiver(rx.clone());
    let mut buffer: Pin<Box<dyn Stream<Item = i32>>> = if ordered {
        Box::pin(source.buffered(size(2)))
    } else {
        Box::pin(source.buffer_unordered(size(2)))
    };
    assert_eq!(run(buffer.next()), Some(1));
    // Leave the buffer alive and idle after receiving the output.
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    let mut cx = Context::from_waker(&waker);
    let mut peer = pin!(rx.recv());
    assert!(peer.as_mut().poll(&mut cx).is_pending());
    tx.try_send(ready(2)).unwrap();
    assert!(woken.0.load(Ordering::SeqCst));
    let Poll::Ready(Ok(value)) = peer.as_mut().poll(&mut cx) else {
        panic!("peer did not receive the value");
    };
    assert_eq!(run(value), 2);
    tx.try_send(ready(3)).unwrap();
    assert_eq!(run(buffer.next()), Some(3));
}

/// What a queue of futures cannot avoid. Only the owner of a selected
/// receive can pass its wake on, by dropping it.
#[test]
fn a_kept_receive_holds_its_wake_until_dropped() {
    let (tx, rx) = channel::unbounded();
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    let mut idle = Box::pin(rx.recv());
    let mut peer = std::pin::pin!(rx.recv());
    assert!(idle
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    let mut cx = Context::from_waker(&waker);
    assert!(peer.as_mut().poll(&mut cx).is_pending());
    tx.try_send(1).unwrap();
    assert!(!woken.0.load(Ordering::SeqCst));
    drop(idle);
    assert!(woken.0.load(Ordering::SeqCst));
    assert_eq!(peer.as_mut().poll(&mut cx), Poll::Ready(Ok(1)));
}

/// A priority channel wakes every waiting receiver, so none can hold back
/// another. A rendezvous stream leaves the line, and the value stays with its
/// sender until someone takes it.
#[test]
fn other_competing_channels_lose_nothing() {
    let (tx, rx) = priority::bounded(2);
    let mut idle = Box::pin(stream::from_priority(rx.clone()));
    cancel_next(&mut idle);
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    let mut peer = std::pin::pin!(rx.recv());
    let mut cx = Context::from_waker(&waker);
    assert!(peer.as_mut().poll(&mut cx).is_pending());
    tx.try_send(1, 'a').unwrap();
    assert!(woken.0.load(Ordering::SeqCst));
    assert_eq!(peer.as_mut().poll(&mut cx), Poll::Ready(Ok((1, 'a'))));

    let (tx, rx) = rendezvous::channel();
    let mut idle = Box::pin(stream::from_rendezvous(rx.clone()));
    cancel_next(&mut idle);
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    let mut cx = Context::from_waker(&waker);
    let mut peer = std::pin::pin!(rx.recv());
    assert!(peer.as_mut().poll(&mut cx).is_pending());
    let mut quiet = Context::from_waker(Waker::noop());
    let mut send = std::pin::pin!(tx.send(7));
    assert!(send.as_mut().poll(&mut quiet).is_pending());
    assert!(woken.0.load(Ordering::SeqCst));
    assert_eq!(peer.as_mut().poll(&mut cx), Poll::Ready(Ok(7)));
    assert_eq!(send.as_mut().poll(&mut quiet), Poll::Ready(Ok(())));
    // The idle stream still works.
    let mut send = std::pin::pin!(tx.send(8));
    assert!(send.as_mut().poll(&mut quiet).is_pending());
    assert_eq!(run(idle.next()), Some(8));
}

#[test]
fn a_dropped_receiver_stream_consumes_nothing() {
    let (tx, rx) = channel::unbounded();
    let mut first = Box::pin(stream::from_receiver(rx.clone()));
    let mut second = Box::pin(stream::from_receiver(rx));
    cancel_next(&mut first);
    cancel_next(&mut second);
    tx.try_send(1).unwrap();
    drop(first);
    assert_eq!(run(second.next()), Some(1));
}

#[test]
fn interval_adapters() {
    let clock = Clock::default();
    let ticks = clock.interval_at(5, NonZeroU64::new(5).unwrap());
    let mut ticks = Box::pin(ritsu::internal::from_sim_interval(ticks));
    cancel_next(&mut ticks);
    clock.advance(10);
    assert_eq!(run(ticks.next()), Some(5));
    assert_eq!(run(ticks.next()), Some(10));
    cancel_next(&mut ticks);
    let (start, period) = (Instant::now(), Duration::from_millis(1));
    let real = stream::from_interval(Interval::at(start, period).unwrap());
    assert_eq!(run(real.take(2).collect()), [start, start + period]);
    // Miri reports a timer thread that outlives the process.
    ritsu::internal::shutdown_idle_timer().unwrap();
}

#[test]
fn adapters_of_sendable_sources_are_sendable() {
    fn check<T: Send>(_: T) {}
    let (_tx, rx) = channel::unbounded::<u8>();
    check(stream::from_receiver(rx.clone()).collect());
    check(stream::from_receiver(rx.clone()).for_each_concurrent(size(1), |_| ready(())));
    check(stream::from_receiver(rx.clone()).timeout(Duration::ZERO));
    let mut pinned = Box::pin(stream::from_receiver(rx).map(ready).buffered(size(1)));
    check(pinned.next());
}

/// Run local tasks for a bounded number of polls. A starved task shows up as
/// None instead of a hang.
fn within_budget<T: 'static>(future: impl Future<Output = T> + 'static) -> Option<T> {
    let ex = LocalExecutor::new();
    let mut task = std::pin::pin!(ex.spawn_local(future));
    for _ in 0..if cfg!(miri) { 20 } else { 200 } {
        ex.tick();
        let polled = task.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        if let Poll::Ready(output) = polled {
            return Some(output.unwrap());
        }
    }
    None
}

#[test]
fn a_busy_source_does_not_starve_admitted_work() {
    // The source spends the whole budget of every poll after one element.
    let jobs = || {
        stream::iter(0u64..)
            .filter(|i| *i == 0)
            .map(|i| async move {
                ritsu::coop::yield_now().await;
                i
            })
    };
    let next = within_budget(async move { pin!(jobs().buffer_unordered(size(4))).next().await });
    assert_eq!(next, Some(Some(0)), "buffer_unordered");
    let next = within_budget(async move { pin!(jobs().buffered(size(4))).next().await });
    assert_eq!(next, Some(Some(0)), "buffered");
    let ran = Rc::new(Cell::new(false));
    let flag = ran.clone();
    within_budget(jobs().for_each_concurrent(size(4), move |job| {
        let flag = flag.clone();
        async move {
            job.await;
            flag.set(true);
        }
    }));
    assert!(ran.get(), "for_each_concurrent");
}

#[test]
fn busy_work_does_not_starve_the_source() {
    // One admitted future spends every budget. A second must still start.
    let started = Rc::new(Cell::new(0));
    let flag = started.clone();
    within_budget(
        stream::iter(0..2)
            .filter(|_| true)
            .for_each_concurrent(size(2), move |_| {
                flag.set(flag.get() + 1);
                async {
                    loop {
                        ritsu::coop::checkpoint().await;
                    }
                }
            }),
    );
    assert_eq!(started.get(), 2);
}

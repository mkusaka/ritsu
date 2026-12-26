use ritsu::{
    channel::{broadcast, mpmc, mpsc, priority, rendezvous, watch},
    io::Interval,
    oneshot,
    sim::Clock,
    stream::{self, Lagged, Stream},
    time::Elapsed,
    LocalExecutor,
};
use std::{
    cell::{Cell, RefCell},
    future::{pending, ready, Future},
    num::{NonZeroU64, NonZeroUsize},
    pin::pin,
    rc::Rc,
    sync::Arc,
    task::{Context, Poll, Waker},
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
    let (tx, rx) = mpmc::unbounded();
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

#[test]
fn a_dropped_receiver_stream_consumes_nothing() {
    let (tx, rx) = mpmc::unbounded();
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
    let mut ticks = Box::pin(stream::from_sim_interval(ticks));
    cancel_next(&mut ticks);
    clock.advance(10);
    assert_eq!(run(ticks.next()), Some(5));
    assert_eq!(run(ticks.next()), Some(10));
    cancel_next(&mut ticks);
    let (start, period) = (Instant::now(), Duration::from_millis(1));
    let real = stream::from_interval(Interval::at(start, period).unwrap());
    assert_eq!(run(real.take(2).collect()), [start, start + period]);
}

#[test]
fn adapters_of_sendable_sources_are_sendable() {
    fn check<T: Send>(_: T) {}
    let (_tx, rx) = mpmc::unbounded::<u8>();
    check(stream::from_receiver(rx.clone()).collect());
    check(stream::from_receiver(rx.clone()).for_each_concurrent(size(1), |_| ready(())));
    check(stream::from_receiver(rx.clone()).timeout(Duration::ZERO));
    let mut pinned = Box::pin(stream::from_receiver(rx).map(ready).buffered(size(1)));
    check(pinned.next());
}

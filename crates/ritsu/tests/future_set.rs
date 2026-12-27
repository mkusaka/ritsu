use ritsu::{
    channel::oneshot,
    future::{
        either, fuse, join_all, race_all, select, shared, try_join_all, Either, Fuse, FutureSet,
        OrderedSet,
    },
    LocalExecutor,
};
use std::{
    cell::{Cell, RefCell},
    future::{pending, poll_fn, ready, Future},
    num::NonZeroUsize,
    panic::{catch_unwind, AssertUnwindSafe},
    pin::{pin, Pin},
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
};

type Log = Rc<RefCell<Vec<usize>>>;
struct Note(Log, usize);
impl Drop for Note {
    fn drop(&mut self) {
        self.0.borrow_mut().push(self.1);
    }
}

#[derive(Default)]
struct Count(AtomicUsize);
impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
fn counted() -> (Arc<Count>, Waker) {
    let count = Arc::new(Count::default());
    (count.clone(), count.into())
}
impl Count {
    fn get(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

fn poll<F: Future + Unpin>(future: &mut F, waker: &Waker) -> Poll<F::Output> {
    Pin::new(future).poll(&mut Context::from_waker(waker))
}

#[test]
fn select_returns_the_unfinished_loser() {
    let ex = LocalExecutor::new();
    let (tx, rx) = oneshot::channel();
    let Either::Right((3, loser)) = ex.run_until(select(rx, ready(3))) else {
        panic!("wrong side");
    };
    tx.send(4).unwrap();
    assert_eq!(ex.run_until(loser), Ok(4));
    assert!(matches!(
        ex.run_until(select(ready(1), ready(2))),
        Either::Left((1, _))
    ));
    assert_eq!(
        ex.run_until(either(pending::<()>(), ready(2))),
        Either::Right(2)
    );
}

#[test]
fn select_drops_both_when_cancelled() {
    let log = Log::default();
    let child = |id| {
        let note = Note(log.clone(), id);
        Box::pin(async move {
            pending::<()>().await;
            drop(note);
        })
    };
    let mut op = Box::pin(select(child(0), child(1)));
    assert!(poll(&mut op, Waker::noop()).is_pending());
    drop(op);
    log.borrow_mut().sort_unstable();
    assert_eq!(*log.borrow(), [0, 1]);
}

#[test]
fn macros_are_flat_biased_and_release_borrows() {
    LocalExecutor::new().run_until(async {
        let (a, b, c) = ritsu::join!(
            async { 1 },
            async {
                ritsu::coop::yield_now().await;
                "two"
            },
            ready(3.0),
        );
        assert_eq!((a, b, c), (1, "two", 3.0));
        assert_eq!(ritsu::join!(ready(1)), (1,));
        for biased in [false, true] {
            let order = RefCell::new(Vec::new());
            let twice = async |id: u32| {
                order.borrow_mut().push(id);
                ritsu::coop::yield_now().await;
                order.borrow_mut().push(id);
            };
            if biased {
                ritsu::join!(biased; twice(1), twice(2), twice(3));
                assert_eq!(*order.borrow(), [1, 2, 3, 1, 2, 3]);
            } else {
                ritsu::join!(twice(1), twice(2), twice(3));
                assert_eq!(*order.borrow(), [1, 2, 3, 2, 3, 1]);
            }
        }
        let mut value = 1;
        let mut edit = async || {
            value += 1;
            value
        };
        let got = ritsu::select! {
            () = pending() => unreachable!(),
            n = edit() => { let next = edit().await; (n, next) },
            _ = async { panic!("polled after a winner") } => unreachable!(),
        };
        assert_eq!(got, (2, 3));
        let mut turn = 0;
        loop {
            turn += 1;
            ritsu::select! { x = ready(turn) => if x == 3 { break } }
        }
        assert_eq!(turn, 3);
    });
}

#[test]
fn select_guards_patterns_and_else() {
    LocalExecutor::new().run_until(async {
        // A disabled future is evaluated but never polled.
        let evaluated = Cell::new(0);
        let make = || {
            evaluated.set(evaluated.get() + 1);
            async { panic!("polled a disabled branch") }
        };
        let got = ritsu::select! {
            biased;
            () = make(), if evaluated.get() == 1 => 1,
            n = ready(2), if evaluated.get() == 0 => n,
        };
        assert_eq!((got, evaluated.get()), (2, 1), "conditions run first");

        // A mismatch disables the branch, not the whole select.
        let got = ritsu::select! {
            Some(n) = ready(None::<i32>) => n,
            Ok(n) = async { ritsu::coop::yield_now().await; Err::<i32, _>(()) } => n,
            n = async { for _ in 0..3 { ritsu::coop::yield_now().await } 5 } => n,
        };
        assert_eq!(got, 5);

        let got = ritsu::select! {
            Some(text) = ready(None::<String>) => text,
            1 | 2 = ready(3), if true => "number".into(),
            _ = pending::<()>(), if false => unreachable!(),
            else => "else".to_string(),
        };
        assert_eq!(got, "else");
        assert_eq!(ritsu::select! { else => 4 }, 4);

        // Non-Copy bindings move into the handler. A top-level mut works.
        let got = ritsu::select! {
            mut text = ready(String::from("a")) => { text.push('b'); text }
        };
        assert_eq!(got, "ab");
        let got = ritsu::select! {
            Some(Ok(text)) = ready(Some(Ok::<_, ()>(String::from("c")))) => { text }
            else => unreachable!(),
        };
        assert_eq!(got, "c");
    });
}

#[test]
fn select_drains_a_set_and_uses_its_borrows() {
    LocalExecutor::new().run_until(async {
        let mut set: FutureSet<_> = (0..5).map(ready).collect();
        let mut sum = 0;
        // Handlers use the set that the future borrowed. The conditions of
        // later branches may read what earlier futures borrow mutably.
        loop {
            ritsu::select! {
                Some(n) = set.next(), if sum < 100 => {
                    sum += n;
                    if n == 4 { set.push(ready(90)); }
                }
                () = pending(), if set.len() > 100 => unreachable!(),
                else => break,
            }
        }
        assert_eq!(sum, 100);
        let result: Result<(), &str> = async {
            ritsu::select! { out = ready(Err("early")) => out?, () = pending() => {} }
            unreachable!()
        }
        .await;
        assert_eq!(result, Err("early"));
    });
}

#[test]
fn select_drops_futures_before_else_and_on_cancellation() {
    let log = Log::default();
    let child = |id| {
        let note = Note(log.clone(), id);
        async move {
            pending::<()>().await;
            drop(note);
        }
    };
    LocalExecutor::new().run_until(async {
        ritsu::select! {
            () = child(0), if false => {}
            None = ready(Some(Note(log.clone(), 1))) => {}
            else => {
                let mut dropped = log.borrow().clone();
                dropped.sort_unstable();
                assert_eq!(dropped, [0, 1]);
            }
        }
    });
    log.borrow_mut().clear();
    let mut op = Box::pin(async {
        ritsu::select! { () = child(2) => {} () = child(3) => {} }
    });
    assert!(poll(&mut op, Waker::noop()).is_pending());
    drop(op);
    log.borrow_mut().sort_unstable();
    assert_eq!(*log.borrow(), [2, 3]);
}

#[test]
#[should_panic(expected = "no else branch")]
fn select_without_an_enabled_branch_panics() {
    LocalExecutor::new().run_until(async {
        ritsu::select! { () = ready(()), if false => {} }
    });
}

#[test]
fn collections_keep_order_and_drop_losers_first() {
    let ex = LocalExecutor::new();
    assert_eq!(
        ex.run_until(race_all(Vec::<std::future::Ready<()>>::new())),
        None
    );
    let delayed = |n: usize| async move {
        for _ in 0..n {
            ritsu::coop::yield_now().await;
        }
        n
    };
    assert_eq!(ex.run_until(join_all([3, 0, 2].map(delayed))), [3, 0, 2]);
    let log = Log::default();
    let noted = |id| {
        let note = Note(log.clone(), id);
        async move {
            if id != 1 {
                pending::<()>().await;
            }
            drop(note);
            id
        }
    };
    ex.run_until(async {
        assert_eq!(race_all([0, 1, 2].map(noted)).await, Some(1));
        assert_eq!(*log.borrow(), [1, 0, 2]);
    });
}

#[test]
fn first_error_drops_siblings_and_values() {
    let log = Log::default();
    let child = |id| {
        let note = Note(log.clone(), id);
        async move {
            match id {
                0 => Ok(note),
                1 => Err("failed"),
                _ => pending().await,
            }
        }
    };
    LocalExecutor::new().run_until(async {
        let result = try_join_all([0, 1, 2].map(child)).await;
        assert_eq!(result.err(), Some("failed"));
        let mut dropped = log.borrow().clone();
        dropped.sort_unstable();
        assert_eq!(dropped, [0, 1, 2]);
        let all = try_join_all([1, 2].map(|x| ready(Ok::<_, ()>(x)))).await;
        assert_eq!(all, Ok(vec![1, 2]));
    });
}

#[test]
fn fuse_drops_early_and_stays_pending() {
    let log = Log::default();
    let note = Note(log.clone(), 0);
    let mut fused = pin!(fuse(async move {
        let _note = note;
    }));
    assert!(!fused.is_terminated());
    assert!(poll(&mut fused, Waker::noop()).is_ready());
    assert_eq!(*log.borrow(), [0]);
    assert!(fused.is_terminated());
    assert!(poll(&mut fused, Waker::noop()).is_pending());
    assert!(poll(
        &mut Fuse::<std::future::Ready<()>>::terminated(),
        Waker::noop()
    )
    .is_pending());
}

#[test]
fn only_woken_children_are_polled() {
    const N: usize = if cfg!(miri) { 50 } else { 1000 };
    let polls = Rc::new(Cell::new(0));
    let mut set = FutureSet::new();
    let mut senders = Vec::new();
    for i in 0..N {
        let (tx, mut rx) = oneshot::channel();
        senders.push(Some(tx));
        let polls = polls.clone();
        set.push(poll_fn(move |cx| {
            polls.set(polls.get() + 1);
            Pin::new(&mut rx).poll(cx).map(|v| (i, v.unwrap()))
        }));
    }
    let (count, waker) = counted();
    let mut cx = Context::from_waker(&waker);
    assert!(set.poll_next(&mut cx).is_pending());
    assert_eq!(polls.get(), N);
    let late = N / 2;
    for i in [late, 3] {
        senders[i].take().unwrap().send(i).unwrap();
    }
    assert_eq!(count.get(), 1, "one wake until the set is polled");
    assert_eq!(set.poll_next(&mut cx), Poll::Ready(Some((late, late))));
    assert_eq!(set.poll_next(&mut cx), Poll::Ready(Some((3, 3))));
    assert!(set.poll_next(&mut cx).is_pending());
    assert_eq!(polls.get(), N + 2);
    assert_eq!(set.len(), N - 2);
}

#[test]
fn a_self_waking_child_cannot_monopolize_a_poll() {
    // No Ritsu executor here, so there is no ambient budget.
    let mut set = FutureSet::new();
    set.push(poll_fn(|cx| {
        cx.waker().wake_by_ref();
        Poll::<()>::Pending
    }));
    let (count, waker) = counted();
    let mut cx = Context::from_waker(&waker);
    assert!(set.poll_next(&mut cx).is_pending());
    assert!(count.get() > 0);
}

#[test]
fn a_panicking_child_leaves_the_set_usable() {
    let log = Log::default();
    let note = Note(log.clone(), 9);
    type Child = Pin<Box<dyn Future<Output = i32>>>;
    let mut set: FutureSet<Child> = FutureSet::new();
    set.push(Box::pin(async move {
        let _note = note;
        panic!("child")
    }));
    set.push(Box::pin(ready(2)));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(catch_unwind(AssertUnwindSafe(|| set.poll_next(&mut cx))).is_err());
    assert_eq!(*log.borrow(), [9]);
    assert_eq!(set.poll_next(&mut cx), Poll::Ready(Some(2)));
    assert_eq!(set.poll_next(&mut cx), Poll::Ready(None));
}

#[test]
fn removal_late_wakes_and_drop_order() {
    let log = Log::default();
    let wakers = Rc::new(RefCell::new(Vec::new()));
    let mut set = FutureSet::new();
    let mut keys = Vec::new();
    for id in 0..4 {
        let (note, wakers) = (Note(log.clone(), id), wakers.clone());
        keys.push(set.push(async move {
            let _note = note;
            poll_fn(|cx| {
                wakers.borrow_mut().push(cx.waker().clone());
                Poll::<()>::Pending
            })
            .await
        }));
    }
    let (count, waker) = counted();
    let mut cx = Context::from_waker(&waker);
    assert!(set.poll_next(&mut cx).is_pending());
    wakers.borrow()[2].wake_by_ref();
    drop(set.remove(keys[2]).unwrap());
    assert!(set.remove(keys[2]).is_none());
    assert!(set.poll_next(&mut cx).is_pending());
    assert_eq!(wakers.borrow().len(), 4, "a removed child is not polled");
    drop(set);
    assert_eq!(*log.borrow(), [2, 0, 1, 3]);
    let before = count.get();
    for waker in wakers.borrow_mut().drain(..) {
        waker.wake();
    }
    assert_eq!(count.get(), before);
}

#[test]
fn wakes_from_threads_are_not_lost() {
    let mut set = FutureSet::new();
    let mut senders = Vec::new();
    for _ in 0..64 {
        let (tx, rx) = oneshot::channel();
        senders.push(tx);
        set.push(rx);
    }
    let mut threads = Vec::new();
    while !senders.is_empty() {
        let part = senders.split_off(senders.len() - 16);
        threads.push(std::thread::spawn(move || {
            for tx in part {
                tx.send(1).unwrap();
            }
        }));
    }
    let total = LocalExecutor::new().run_until(async {
        let mut total = 0;
        while let Some(value) = set.next().await {
            total += value.unwrap();
        }
        total
    });
    assert_eq!(total, 64);
    for thread in threads {
        thread.join().unwrap();
    }
}

#[test]
fn ordered_set_bounds_admission_and_order() {
    let mut set = OrderedSet::new(NonZeroUsize::new(2).unwrap());
    let (first, rx) = oneshot::channel();
    set.try_push(rx).ok().unwrap();
    let (second, rx) = oneshot::channel();
    set.try_push(rx).ok().unwrap();
    let (third, rx) = oneshot::channel();
    let rejected = set.try_push(rx).unwrap_err();
    let mut cx = Context::from_waker(Waker::noop());
    second.send(2).unwrap();
    assert!(set.poll_next(&mut cx).is_pending());
    assert!(set.is_full(), "a waiting output still occupies its slot");
    first.send(1).unwrap();
    assert_eq!(set.poll_next(&mut cx), Poll::Ready(Some(Ok(1))));
    set.try_push(rejected).ok().unwrap();
    third.send(3).unwrap();
    assert_eq!(set.poll_next(&mut cx), Poll::Ready(Some(Ok(2))));
    assert_eq!(set.poll_next(&mut cx), Poll::Ready(Some(Ok(3))));
    assert_eq!(set.poll_next(&mut cx), Poll::Ready(None));
    assert!(set.is_empty());
}

#[test]
fn shared_survives_the_driving_clone() {
    let (tx, rx) = oneshot::channel();
    let mut first = shared(async move { rx.await.unwrap() });
    let mut second = first.clone();
    let (one, waker_one) = counted();
    let (two, waker_two) = counted();
    assert!(poll(&mut second, &waker_two).is_pending());
    assert!(poll(&mut first, &waker_one).is_pending());
    drop(first);
    tx.send("value".to_string()).unwrap();
    assert_eq!((one.get(), two.get()), (0, 1));
    assert_eq!(second.peek(), None);
    assert_eq!(poll(&mut second, &waker_two), Poll::Ready("value".into()));
    assert_eq!(poll(&mut second, &waker_two), Poll::Ready("value".into()));
    assert_eq!(second.clone().peek(), Some("value".into()));
}

#[test]
fn shared_wakes_one_clone_until_completion() {
    // The future completes on its fourth poll.
    let inner: Rc<RefCell<Option<Waker>>> = Rc::default();
    let (slot, mut polls) = (inner.clone(), 0);
    let first = shared(poll_fn(move |cx| {
        *slot.borrow_mut() = Some(cx.waker().clone());
        polls += 1;
        if polls == 4 {
            Poll::Ready(polls)
        } else {
            Poll::Pending
        }
    }));
    let (counts, wakers): (Vec<_>, Vec<_>) = (0..5).map(|_| counted()).unzip();
    let counts = || counts.iter().map(|count| count.get()).collect::<Vec<_>>();
    let step = || inner.borrow().as_ref().unwrap().wake_by_ref();
    let mut clones: Vec<_> = (0..5).map(|_| Some(first.clone())).collect();
    drop(first);
    for (clone, waker) in clones.iter_mut().zip(&wakers) {
        assert!(poll(clone.as_mut().unwrap(), waker).is_pending());
    }
    // The first clone drove the future, so it alone is woken, once.
    step();
    step();
    assert_eq!(counts(), [1, 0, 0, 0, 0]);
    assert!(poll(clones[0].as_mut().unwrap(), &wakers[0]).is_pending());
    // Dropping a driver that owes no poll wakes nobody.
    clones[0] = None;
    assert_eq!(counts(), [1, 0, 0, 0, 0]);
    step();
    assert_eq!(counts(), [1, 1, 0, 0, 0]);
    // A woken clone that is dropped passes its turn on, repeatedly.
    clones[1] = None;
    assert_eq!(counts(), [1, 1, 1, 0, 0]);
    clones[2] = None;
    assert_eq!(counts(), [1, 1, 1, 1, 0]);
    assert!(poll(clones[3].as_mut().unwrap(), &wakers[3]).is_pending());
    step();
    let last = poll(clones[3].as_mut().unwrap(), &wakers[3]);
    assert_eq!(last, Poll::Ready(4));
    assert_eq!(counts(), [1, 1, 1, 2, 1], "completion wakes the rest");
}

#[test]
fn shared_drops_the_future_once() {
    let log = Log::default();
    let note = Note(log.clone(), 1);
    let first = shared(async move {
        let _note = note;
        pending::<()>().await
    });
    let mut second = first.clone();
    assert!(poll(&mut second, Waker::noop()).is_pending());
    drop(second);
    assert!(log.borrow().is_empty());
    drop(first);
    assert_eq!(*log.borrow(), [1]);
}

#[test]
fn shared_panic_poisons_other_clones() {
    let log = Log::default();
    let note = Note(log.clone(), 1);
    let (tx, rx) = oneshot::channel::<()>();
    let mut first = shared(async move {
        let _note = note;
        let _ = rx.await;
        if true {
            panic!("original");
        }
    });
    let mut second = first.clone();
    let (count, waker) = counted();
    assert!(poll(&mut second, &waker).is_pending());
    tx.send(()).unwrap();
    assert_eq!(count.get(), 1);
    let payload = catch_unwind(AssertUnwindSafe(|| poll(&mut first, Waker::noop()))).unwrap_err();
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"original"));
    assert_eq!(*log.borrow(), [1]);
    for _ in 0..2 {
        let payload = catch_unwind(AssertUnwindSafe(|| poll(&mut second, &waker))).unwrap_err();
        let text = payload.downcast_ref::<&str>().unwrap();
        assert!(text.contains("shared future panicked"), "{text}");
    }
}

#[test]
fn shared_wake_during_a_poll_reaches_a_busy_clone() {
    // The second clone is polled from inside the first clone's poll and finds
    // the future busy. It must inherit the wake if the first is dropped.
    type Inner = Pin<Box<dyn Future<Output = i32>>>;
    type Slot = Rc<RefCell<Option<ritsu::future::Shared<Inner>>>>;
    let slot = Slot::default();
    let (count, waker) = counted();
    let inner = {
        let (slot, waker) = (slot.clone(), waker.clone());
        let mut polls = 0;
        poll_fn(move |cx| {
            polls += 1;
            if polls == 2 {
                return Poll::Ready(7);
            }
            cx.waker().wake_by_ref();
            let mut second = slot.borrow_mut();
            assert!(poll(second.as_mut().unwrap(), &waker).is_pending());
            Poll::Pending
        })
    };
    let mut first = shared(Box::pin(inner) as Inner);
    *slot.borrow_mut() = Some(first.clone());
    assert!(poll(&mut first, Waker::noop()).is_pending());
    drop(first);
    assert_eq!(count.get(), 1);
    let mut second = slot.borrow_mut().take().unwrap();
    assert_eq!(poll(&mut second, &waker), Poll::Ready(7));
}

#[test]
fn shared_across_threads() {
    let (tx, rx) = oneshot::channel();
    let future = shared(async move {
        for _ in 0..100 {
            ritsu::coop::yield_now().await;
        }
        rx.await.unwrap()
    });
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let future = future.clone();
            std::thread::spawn(move || LocalExecutor::new().run_until(future))
        })
        .collect();
    drop(future);
    tx.send(11).unwrap();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), 11);
    }
}

#[test]
fn sendable_children_make_sendable_sets() {
    fn check<T: Send>(_: T) {}
    check(FutureSet::<std::future::Ready<u8>>::new());
    check(OrderedSet::<std::future::Ready<u8>>::new(NonZeroUsize::MIN));
    check(shared(ready(1)));
    check(join_all([ready(1)]));
    check(race_all([ready(1)]));
    check(select(ready(1), ready(2)));
    check(async { ritsu::join!(ready(1), ritsu::coop::yield_now()) });
}

/// A future that keeps its captures after it completed.
fn keep_until_dropped<T: Unpin, O: Unpin + Clone>(kept: T, output: O) -> impl Future<Output = O> {
    poll_fn(move |_| {
        let _ = &kept;
        Poll::Ready(output.clone())
    })
}

#[test]
fn a_completed_side_is_dropped_before_its_sibling_ends() {
    async fn drain(rx: ritsu::channel::Receiver<()>) -> Result<(), ()> {
        while rx.recv().await.is_ok() {}
        Ok(())
    }
    let finished = |future: Pin<Box<dyn Future<Output = ()>>>| {
        let mut future = future;
        (0..5).any(|_| poll(&mut future, Waker::noop()).is_ready())
    };
    let (tx, rx) = ritsu::channel::bounded(1);
    assert!(finished(Box::pin(async {
        let left = keep_until_dropped(tx, Ok(()));
        ritsu::future::try_join(left, drain(rx)).await.unwrap();
    })));
    let (tx, rx) = ritsu::channel::bounded(1);
    assert!(finished(Box::pin(async {
        let _ = ritsu::future::join(drain(rx), keep_until_dropped(tx, ())).await;
    })));
    let (tx, rx) = ritsu::channel::bounded(1);
    assert!(finished(Box::pin(async {
        let _ = ritsu::join!(ready(1), keep_until_dropped(tx, ()), drain(rx));
    })));
}

#[test]
fn joins_give_every_branch_a_budget() {
    // Each branch but one spends every budget until that one has passed a
    // checkpoint.
    async fn hog(stop: Rc<Cell<bool>>) {
        while !stop.get() {
            ritsu::coop::checkpoint().await;
        }
    }
    async fn victim(stop: Rc<Cell<bool>>) {
        ritsu::coop::checkpoint().await;
        stop.set(true);
    }
    type Case = fn(Rc<Cell<bool>>) -> Pin<Box<dyn Future<Output = ()>>>;
    let finishes = |make: Case| {
        let ex = LocalExecutor::new();
        let stop = Rc::new(Cell::new(false));
        let mut task = Box::pin(ex.spawn_local(make(stop.clone())));
        (0..20).any(|_| {
            ex.tick();
            poll(&mut task, Waker::noop()).is_ready()
        })
    };
    assert!(finishes(|s| Box::pin(async move {
        ritsu::future::join(hog(s.clone()), victim(s)).await;
    })));
    assert!(finishes(|s| Box::pin(async move {
        let left = async {
            hog(s.clone()).await;
            Ok::<_, ()>(())
        };
        let right = async {
            victim(s.clone()).await;
            Ok::<_, ()>(())
        };
        ritsu::future::try_join(left, right).await.unwrap();
    })));
    assert!(finishes(|s| Box::pin(async move {
        ritsu::join!(hog(s.clone()), victim(s.clone()));
    })));
    assert!(finishes(|s| Box::pin(async move {
        ritsu::join!(hog(s.clone()), victim(s.clone()), hog(s.clone()));
    })));
    assert!(finishes(|s| Box::pin(async move {
        ritsu::join!(hog(s.clone()), hog(s.clone()), victim(s.clone()));
    })));
}

#[test]
fn unobserved_join_outputs_cannot_replace_an_error_or_escape_cancellation() {
    struct Fails(Log, usize);
    impl Drop for Fails {
        fn drop(&mut self) {
            self.0.borrow_mut().push(self.1);
            panic!("unobserved result");
        }
    }

    let count = 3;
    for cancel in [false, true] {
        let log = Log::default();
        let inputs = (0..=count).map(|i| {
            let log = log.clone();
            async move {
                if i < count {
                    Ok(Fails(log, i))
                } else if cancel {
                    pending().await
                } else {
                    Err("child error")
                }
            }
        });
        let observed = catch_unwind(AssertUnwindSafe(|| {
            let mut all = Box::pin(try_join_all(inputs));
            let outcome = all.as_mut().poll(&mut Context::from_waker(Waker::noop()));
            if cancel {
                assert!(outcome.is_pending());
            } else {
                assert!(matches!(outcome, Poll::Ready(Err("child error"))));
            }
            drop(all);
        }));
        assert!(observed.is_ok(), "abandoned output escaped the join");
        assert_eq!(*log.borrow(), (0..count).collect::<Vec<_>>());
    }
}

struct Hostile(Log, usize);
impl Drop for Hostile {
    fn drop(&mut self) {
        self.0.borrow_mut().push(self.1);
        panic!("abandoned set member");
    }
}

#[test]
fn dropping_pending_set_isolates_each_child() {
    let log = Log::default();
    let mut set = FutureSet::new();
    let count = 3;
    for i in 0..count {
        let member = Hostile(log.clone(), i);
        set.push(async move {
            let _owner = member;
            pending::<()>().await;
        });
    }
    assert!(set
        .poll_next(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    assert!(catch_unwind(AssertUnwindSafe(|| drop(set))).is_ok());
    assert_eq!(*log.borrow(), (0..count).collect::<Vec<_>>());
}

#[test]
fn ordered_set_isolates_each_early_output_after_cancelling_children() {
    let log = Log::default();
    let count = 3;
    let mut set = OrderedSet::new(NonZeroUsize::new(count + 1).unwrap());
    for i in 0..=count {
        let log = log.clone();
        set.try_push(async move {
            if i == 0 {
                let _pending = Note(log.clone(), 0);
                pending::<()>().await;
            }
            Hostile(log, i)
        })
        .ok()
        .unwrap();
    }
    assert!(set
        .poll_next(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    assert!(catch_unwind(AssertUnwindSafe(|| drop(set))).is_ok());
    assert_eq!(*log.borrow(), (0..=count).collect::<Vec<_>>());
}

#[test]
fn abandoning_set_retires_hostile_registered_parent() {
    struct Parent(Arc<AtomicUsize>);
    impl Wake for Parent {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(2, Ordering::SeqCst);
        }
    }
    impl Drop for Parent {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("parent retired");
        }
    }
    let mut set = FutureSet::new();
    set.push(pending::<()>());
    let drops = Arc::new(AtomicUsize::new(0));
    let parent = Waker::from(Arc::new(Parent(drops.clone())));
    assert!(set
        .poll_next(&mut Context::from_waker(&parent))
        .is_pending());
    drop(parent);
    assert!(catch_unwind(AssertUnwindSafe(|| drop(set))).is_ok());
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn panic_while_yielding_does_not_lose_the_ready_child() {
    struct Parent;
    impl Wake for Parent {
        fn wake(self: Arc<Self>) {
            panic!("yield callback");
        }
    }
    let parent = Waker::from(Arc::new(Parent));
    let mut set = FutureSet::new();
    set.push(ready(13));
    LocalExecutor::new().run_until(async {
        for _ in 0..ritsu::coop::DEFAULT_BUDGET {
            ritsu::coop::checkpoint().await;
        }
        let mut cx = Context::from_waker(&parent);
        assert!(catch_unwind(AssertUnwindSafe(|| set.poll_next(&mut cx))).is_err());
    });
    assert_eq!(
        set.poll_next(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Some(13))
    );
}

#[test]
fn polling_failure_and_displaced_output_preserve_the_initial_panic() {
    struct Child(Log, bool);
    impl Future for Child {
        type Output = Hostile;
        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Hostile> {
            if self.1 {
                panic!("poll");
            }
            Poll::Ready(Hostile(self.0.clone(), 1))
        }
    }
    impl Drop for Child {
        fn drop(&mut self) {
            self.0.borrow_mut().push(0);
            panic!("child destructor");
        }
    }
    for poll_fails in [false, true] {
        let mut set = FutureSet::new();
        let log = Log::default();
        set.push(Child(log.clone(), poll_fails));
        let result = catch_unwind(AssertUnwindSafe(|| {
            set.poll_next(&mut Context::from_waker(Waker::noop()))
        }));
        let panic = result.err().expect("missing original panic");
        let expected = if poll_fails {
            "poll"
        } else {
            "child destructor"
        };
        assert_eq!(panic.downcast_ref::<&str>(), Some(&expected));
        assert!(set.is_empty());
        assert_eq!(*log.borrow(), if poll_fails { vec![0] } else { vec![0, 1] });
    }
}

#[test]
fn shared_retires_panicking_child_before_poisoning_other_clones() {
    #[derive(Clone, Debug)]
    struct Product(Log);
    impl Drop for Product {
        fn drop(&mut self) {
            self.0.borrow_mut().push(1);
            panic!("displaced output");
        }
    }
    struct Child(Log, bool);
    impl Future for Child {
        type Output = Product;
        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Product> {
            if self.1 {
                panic!("poll");
            }
            Poll::Ready(Product(self.0.clone()))
        }
    }
    impl Drop for Child {
        fn drop(&mut self) {
            self.0.borrow_mut().push(0);
            panic!("child destructor");
        }
    }
    for poll_fails in [false, true] {
        let log = Log::default();
        let mut first = shared(Child(log.clone(), poll_fails));
        let mut second = first.clone();
        let original =
            catch_unwind(AssertUnwindSafe(|| poll(&mut first, Waker::noop()))).unwrap_err();
        let expected = if poll_fails {
            "poll"
        } else {
            "child destructor"
        };
        assert_eq!(original.downcast_ref::<&str>(), Some(&expected));
        assert_eq!(*log.borrow(), if poll_fails { vec![0] } else { vec![0, 1] });
        let later =
            catch_unwind(AssertUnwindSafe(|| poll(&mut second, Waker::noop()))).unwrap_err();
        assert!(later
            .downcast_ref::<&str>()
            .unwrap()
            .contains("shared future panicked"));
    }
}

#[test]
fn a_terminal_self_wake_cannot_strand_clones_or_hide_the_original_panic() {
    struct Hostile;
    impl Wake for Hostile {
        fn wake(self: Arc<Self>) {
            panic!("observer");
        }
    }

    for fails in [false, true] {
        let relay = Rc::new(RefCell::new(None));
        let saved = relay.clone();
        let mut driver = shared(poll_fn(move |cx| {
            if saved.borrow().is_none() {
                *saved.borrow_mut() = Some(cx.waker().clone());
                return Poll::Pending;
            }
            // Select this driver during its final poll. Withdrawing the
            // selected driver used to wake one clone before the batch.
            cx.waker().wake_by_ref();
            assert!(!fails, "child");
            Poll::Ready(37)
        }));
        let mut hostile = driver.clone();
        let mut last = driver.clone();
        let (calls, observer) = counted();
        assert!(poll(&mut driver, Waker::noop()).is_pending());
        assert!(poll(&mut hostile, &Waker::from(Arc::new(Hostile))).is_pending());
        assert!(poll(&mut last, &observer).is_pending());
        relay.borrow().as_ref().unwrap().wake_by_ref();

        let panic =
            catch_unwind(AssertUnwindSafe(|| poll(&mut driver, Waker::noop()))).unwrap_err();
        let expected = if fails { "child" } else { "observer" };
        assert_eq!(panic.downcast_ref::<&str>(), Some(&expected));
        assert_eq!(calls.get(), 1);
        if fails {
            assert!(catch_unwind(AssertUnwindSafe(|| poll(&mut last, &observer))).is_err());
        } else {
            assert_eq!(poll(&mut last, &observer), Poll::Ready(37));
        }
    }
}

#[test]
fn a_panicked_child_cannot_take_the_next_parent_registration() {
    type Child = Pin<Box<dyn Future<Output = ()>>>;
    let mut set = FutureSet::<Child>::new();
    let old = Rc::new(RefCell::new(None));
    let saved = old.clone();
    set.push(Box::pin(poll_fn(move |cx| {
        *saved.borrow_mut() = Some(cx.waker().clone());
        panic!("child");
    })));
    let live = Rc::new(RefCell::new(None));
    let saved = live.clone();
    set.push(Box::pin(poll_fn(move |cx| {
        *saved.borrow_mut() = Some(cx.waker().clone());
        Poll::Pending
    })));

    let mut initial = Context::from_waker(Waker::noop());
    assert!(catch_unwind(AssertUnwindSafe(|| set.poll_next(&mut initial))).is_err());
    let (calls, parent) = counted();
    let mut cx = Context::from_waker(&parent);
    assert!(set.poll_next(&mut cx).is_pending());
    old.borrow_mut().take().unwrap().wake();
    assert_eq!(calls.get(), 0);
    live.borrow_mut().take().unwrap().wake();
    assert_eq!(calls.get(), 1);
}

#[test]
fn a_panicking_final_registration_does_not_abort_pending_child_cleanup() {
    struct Observer;
    // Not Waker::noop: its destructor panics.
    #[allow(clippy::manual_noop_waker)]
    impl Wake for Observer {
        fn wake(self: Arc<Self>) {
            // This registration is only retired, never selected.
            drop(self);
        }
    }
    impl Drop for Observer {
        fn drop(&mut self) {
            panic!("registration");
        }
    }

    struct Payload(Rc<Cell<usize>>);
    impl Drop for Payload {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
            panic!("pending child");
        }
    }

    let drops = Rc::new(Cell::new(0));
    let child = Payload(drops.clone());
    let mut last = shared(async move {
        let _owned = child;
        pending::<()>().await;
    });
    let waker = Waker::from(Arc::new(Observer));
    assert!(poll(&mut last, &waker).is_pending());
    drop(waker);
    let error = catch_unwind(AssertUnwindSafe(|| drop(last))).unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"registration"));
    assert_eq!(drops.get(), 1);
}

#[test]
fn a_cached_shared_value_cannot_replace_the_owners_panic() {
    struct Cached(Arc<AtomicUsize>);
    impl Drop for Cached {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("cached value");
        }
    }

    let drops = Arc::new(AtomicUsize::new(0));
    let mut last = shared(ready(Arc::new(Cached(drops.clone()))));
    assert!(poll(&mut last, Waker::noop()).is_ready());
    let error = catch_unwind(AssertUnwindSafe(move || {
        let _owner = last;
        panic!("owner");
    }))
    .unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"owner"));
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn an_empty_reusable_set_releases_the_previous_parent() {
    let (parent, waker) = counted();
    let mut cx = Context::from_waker(&waker);
    let mut complete = FutureSet::new();
    complete.push(ready(7));
    assert_eq!(complete.poll_next(&mut cx), Poll::Ready(Some(7)));
    assert_eq!(Arc::strong_count(&parent), 2);

    let mut cancelled = FutureSet::new();
    let key = cancelled.push(pending::<()>());
    assert!(cancelled.poll_next(&mut cx).is_pending());
    assert_eq!(Arc::strong_count(&parent), 3);
    drop(cancelled.remove(key).unwrap());
    assert_eq!(Arc::strong_count(&parent), 2);

    let mut failed = FutureSet::new();
    failed.push(async { panic!("child failed") });
    assert!(catch_unwind(AssertUnwindSafe(|| failed.poll_next(&mut cx))).is_err());
    assert_eq!(Arc::strong_count(&parent), 2);
    assert!(complete.is_empty() && cancelled.is_empty() && failed.is_empty());
}

#[test]
fn cancelled_set_waits_release_only_their_parent_registration() {
    let (old, waker) = counted();
    let mut cx = Context::from_waker(&waker);
    let (send, receive) = oneshot::channel();
    let mut set = FutureSet::new();
    let key = set.push(receive);
    {
        let mut wait = pin!(set.next_with_key());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        assert_eq!(Arc::strong_count(&old), 3);
    }
    assert_eq!(Arc::strong_count(&old), 2);
    send.send(17).unwrap();
    assert_eq!(old.get(), 0);
    let next = LocalExecutor::new().run_until(set.next_with_key());
    assert_eq!(next, Some((key, Ok(17))));

    let (send, receive) = oneshot::channel();
    let mut ordered = OrderedSet::new(NonZeroUsize::new(2).unwrap());
    assert!(ordered.try_push(receive).is_ok());
    let (later, second) = oneshot::channel();
    later.send(31).unwrap();
    assert!(ordered.try_push(second).is_ok());
    {
        let mut wait = pin!(ordered.next());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
    }
    assert_eq!(Arc::strong_count(&old), 2);
    send.send(29).unwrap();
    assert_eq!(old.get(), 0);
    let executor = LocalExecutor::new();
    assert_eq!(executor.run_until(ordered.next()), Some(Ok(29)));
    assert_eq!(executor.run_until(ordered.next()), Some(Ok(31)));
}

//! `JoinSet`, `TaskGroup` and `shield` with real workers. The tests come from
//! crates/ritsu/tests/join_set.rs and shield.rs, and keep their names.
use ritsu_core_proto::{
    runtime::{self, Builder, JoinKey, Runtime},
    task::JoinError,
};
use std::{
    future::{pending, poll_fn, Future},
    pin::{pin, Pin},
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc, Arc, Mutex,
    },
    task::{Context, Poll, Wake, Waker},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(60);

/// Ends the process instead of waiting forever for a lost wake.
fn block_on<F: Future>(future: F) -> F::Output {
    let (ended, wait) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if wait.recv_timeout(LIMIT) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!("no progress within {LIMIT:?}");
            std::process::abort();
        }
    });
    let output = runtime::block_on(future);
    drop(ended);
    output
}

fn runtime(workers: usize) -> Runtime {
    Builder::new(workers).build().unwrap()
}

fn wait_until(is_true: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !is_true() {
        assert!(start.elapsed() < LIMIT, "no progress");
        std::thread::yield_now();
    }
}

#[derive(Default)]
struct Counter(AtomicUsize);
impl Wake for Counter {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, SeqCst);
    }
}

fn is_pending(future: Pin<&mut impl Future>, waker: &Waker) -> bool {
    future.poll(&mut Context::from_waker(waker)).is_pending()
}

/// Opened by the test. A task waits for it.
#[derive(Clone, Default)]
struct Gate(Arc<Mutex<(bool, Option<Waker>)>>);
impl Gate {
    fn open(&self) {
        let waker = {
            let mut state = self.0.lock().unwrap();
            state.0 = true;
            state.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
    async fn passed(self) {
        poll_fn(|context| {
            let mut state = self.0.lock().unwrap();
            if state.0 {
                return Poll::Ready(());
            }
            state.1 = Some(context.waker().clone());
            Poll::Pending
        })
        .await;
    }
}

fn cancelled<T>(result: &Result<T, JoinError>) -> bool {
    matches!(result, Err(error) if error.is_cancelled())
}

#[test]
fn abandoned_join_removes_parent_then_abort_retains_key() {
    for workers in [1, 2] {
        let runtime = runtime(workers);
        let mut set = runtime.join_set();
        let keys: Vec<JoinKey> = (0..8).map(|_| set.spawn(pending::<usize>())).collect();
        let (one, two) = (Arc::new(Counter::default()), Arc::new(Counter::default()));
        {
            let mut wait = pin!(set.join_next());
            assert!(is_pending(wait.as_mut(), &one.clone().into()));
            assert!(is_pending(wait.as_mut(), &two.clone().into()));
            assert_eq!(Arc::strong_count(&one), 1);
        }
        assert_eq!(Arc::strong_count(&two), 1);
        for key in keys.into_iter().rev() {
            set.abort_handle(key).unwrap().abort();
            let (joined, result) = block_on(set.join_next()).unwrap();
            assert!(joined == key && cancelled(&result));
            assert!(set.abort_handle(key).is_none());
            let fresh = set.spawn(async { 42 });
            assert_ne!(key, fresh);
            assert!(set.abort_handle(key).is_none());
            assert_eq!(block_on(set.join_next()).unwrap(), (fresh, Ok(42)));
        }
        assert_eq!(one.0.load(SeqCst) + two.0.load(SeqCst), 0);
        runtime.shutdown(LIMIT).unwrap();
    }
}

#[test]
fn abort_all_and_shutdown_deliver_each_member_once() {
    let runtime = runtime(2);
    let mut set = runtime.join_set();
    let mut keys: Vec<_> = (0..8).map(|_| set.spawn(pending::<usize>())).collect();
    assert!(is_pending(pin!(set.join_next()), Waker::noop()));
    set.abort_all();
    runtime.shutdown(LIMIT).unwrap();
    // After the shutdown a child is cancelled and still joined.
    keys.push(set.spawn(async { 1 }));
    while let Some((key, result)) = block_on(set.join_next()) {
        assert!(cancelled(&result));
        keys.remove(keys.iter().position(|other| *other == key).unwrap());
    }
    assert!(keys.is_empty());
}

#[test]
fn abandoned_ordered_wait_keeps_front_and_releases_parent() {
    let runtime = runtime(2);
    let mut group = runtime.group();
    group.spawn(pending::<usize>());
    let ready = runtime.spawn(async { 42 });
    wait_until(|| ready.is_finished());
    group.add(ready);
    let parent = Arc::new(Counter::default());
    {
        let mut wait = pin!(group.join_next());
        assert!(is_pending(wait.as_mut(), &parent.clone().into()));
        assert_eq!(Arc::strong_count(&parent), 2);
    }
    assert_eq!(Arc::strong_count(&parent), 1);
    assert_eq!(group.len(), 2);
    group.abort_all();
    assert!(cancelled(&block_on(group.join_next()).unwrap()));
    assert_eq!(parent.0.load(SeqCst), 0);
    group.spawn(async { 7 });
    assert_eq!(block_on(group.join_all()), [Ok(42), Ok(7)]);
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
fn escaped_waker_and_stale_abort_leave_successor_live() {
    let runtime = runtime(2);
    let mut set = runtime.join_set();
    let (sender, escaped) = mpsc::channel();
    let original = set.spawn(poll_fn(move |context| {
        sender.send(context.waker().clone()).unwrap();
        Poll::<usize>::Pending
    }));
    let old_wake = escaped.recv_timeout(LIMIT).unwrap();
    let stale = set.abort_handle(original).unwrap();
    stale.abort();
    let (key, result) = block_on(set.join_next()).unwrap();
    assert!(key == original && cancelled(&result));

    let gate = Gate::default();
    let passed = gate.clone().passed();
    let successor = set.spawn(async move {
        passed.await;
        42
    });
    old_wake.wake_by_ref();
    stale.abort();
    old_wake.wake();
    stale.clone().abort();
    gate.open();
    assert_eq!(block_on(set.join_next()).unwrap(), (successor, Ok(42)));
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
fn finish_during_a_scan_keeps_the_exact_generation() {
    for (selected, sibling) in [(0, 6), (3, 6), (4, 0), (7, 0)] {
        let runtime = runtime(1);
        let mut set = runtime.join_set();
        let mut members: Vec<_> = (0..8)
            .map(|number| {
                let gate = Gate::default();
                let passed = gate.clone().passed();
                let key = set.spawn(async move {
                    passed.await;
                    number
                });
                (key, gate, number)
            })
            .collect();
        assert!(is_pending(pin!(set.join_next()), Waker::noop()));

        let (target, gate, number) = members.remove(selected);
        gate.open();
        assert_eq!(block_on(set.join_next()).unwrap(), (target, Ok(number)));
        // The place of the joined child is used again. Its key names nobody.
        let fresh = set.spawn(pending());
        assert_ne!(fresh, target);
        assert!(set.abort_handle(target).is_none());

        let (peer, gate, number) = members.remove(sibling);
        gate.open();
        assert_eq!(block_on(set.join_next()).unwrap(), (peer, Ok(number)));
        assert!(set.abort_handle(peer).is_none() && set.abort_handle(fresh).is_some());

        set.abort_all();
        let mut left: Vec<_> = members.iter().map(|member| member.0).collect();
        left.push(fresh);
        while let Some((key, result)) = block_on(set.join_next()) {
            assert!(cancelled(&result));
            left.remove(left.iter().position(|other| *other == key).unwrap());
        }
        assert!(left.is_empty());
    }
}

#[test]
fn sparse_terminal_members_keep_their_payloads_across_bulk_abort() {
    let runtime = runtime(1);
    let mut set = runtime.join_set();
    let mut members = Vec::new();
    let parent = Arc::new(Counter::default());
    for batch in [8, 2] {
        for _ in 0..batch {
            let (gate, value) = (Gate::default(), Arc::new(()));
            let (passed, output) = (gate.clone().passed(), value.clone());
            let key = set.spawn(async move {
                passed.await;
                output
            });
            members.push((key, gate, value));
        }
        assert!(is_pending(pin!(set.join_next()), &parent.clone().into()));
        assert_eq!(Arc::strong_count(&parent), 1);
        if batch == 8 {
            // Leave holes. The next batch fills two of them.
            for index in [6, 4, 2, 0] {
                let (key, gate, value) = members.remove(index);
                gate.open();
                let (joined, output) = block_on(set.join_next()).unwrap();
                assert!(joined == key && Arc::ptr_eq(&output.unwrap(), &value));
            }
        }
    }
    members.iter().for_each(|member| member.1.open());
    // The only worker runs this after all of them.
    block_on(runtime.spawn(async {})).unwrap();
    set.abort_all();
    set.abort_all();
    runtime.shutdown(LIMIT).unwrap();
    while let Some((key, output)) = block_on(set.join_next()) {
        let index = members.iter().position(|member| member.0 == key).unwrap();
        let (_, _, value) = members.swap_remove(index);
        assert!(Arc::ptr_eq(&output.unwrap(), &value));
        assert_eq!(Arc::strong_count(&value), 1, "delivered once");
    }
    assert!(members.is_empty());
    assert_eq!(parent.0.load(SeqCst), 0);
}

/// Counts its drops, and can panic in them.
struct Loud(Arc<AtomicUsize>, bool);
impl Drop for Loud {
    fn drop(&mut self) {
        self.0.fetch_add(1, SeqCst);
        if self.1 {
            panic!("a scripted destructor");
        }
    }
}

#[test]
fn detach_on_either_side_of_finish_and_join_after_take() {
    let runtime = runtime(1);
    let drops = Arc::new(AtomicUsize::new(0));
    let gate = Gate::default();
    let passed = gate.clone().passed();
    let first = Loud(drops.clone(), false);
    let early = runtime.spawn(async move {
        passed.await;
        first
    });
    drop(early.detach_on_drop());
    gate.open();
    wait_until(|| drops.load(SeqCst) == 1);

    let late = runtime.spawn(std::future::ready(Loud(drops.clone(), false)));
    wait_until(|| late.is_finished());
    drop(late.detach_on_drop());
    wait_until(|| drops.load(SeqCst) == 2);

    let mut taken = runtime.spawn(std::future::ready(Loud(drops.clone(), false)));
    let output = block_on(&mut taken).unwrap();
    let mut set = runtime.join_set();
    let key: JoinKey = set.add(taken);
    let (joined, result) = block_on(set.join_next()).unwrap();
    assert!(joined == key && cancelled(&result));
    assert!(block_on(set.join_next()).is_none());
    runtime.shutdown(LIMIT).unwrap();
    assert_eq!(drops.load(SeqCst), 2);
    drop(output);
    assert_eq!(drops.load(SeqCst), 3);
}

#[test]
fn dropping_a_collection_drops_every_child_and_every_result() {
    let drops = Arc::new(AtomicUsize::new(0));
    let runtime = runtime(2);
    let loud = |panics| Loud(drops.clone(), panics);
    let mut set = runtime.join_set();
    set.spawn(std::future::ready(loud(true)));
    let held = loud(false);
    set.spawn(async move {
        pending::<()>().await;
        held
    });
    drop(set);
    let mut group = runtime.group();
    for panics in [true, false, true] {
        let task = runtime.spawn(std::future::ready(loud(panics)));
        wait_until(|| task.is_finished());
        group.add(task);
    }
    group.spawn(pending());
    // One poll takes the three results into the vector of the wait.
    assert!(is_pending(pin!(group.join_all()), Waker::noop()));
    runtime.shutdown(LIMIT).unwrap();
    assert_eq!(drops.load(SeqCst), 5);
}

#[test]
fn a_shielded_section_goes_on_after_the_caller_left() {
    let runtime = runtime(1);
    let spawner = runtime.spawner();
    let (gate, value) = (Gate::default(), Arc::new(Mutex::new(0)));
    let section = |passed, value: Arc<Mutex<i32>>| async move {
        *value.lock().unwrap() = 1;
        Gate::passed(passed).await;
        *value.lock().unwrap() = 2;
    };
    // Never polled, so the section never starts.
    drop(spawner.shield(section(gate.clone(), value.clone())));
    assert_eq!((*value.lock().unwrap(), Arc::strong_count(&value)), (0, 1));

    let mut call = Box::pin(spawner.shield(section(gate.clone(), value.clone())));
    assert!(is_pending(call.as_mut(), Waker::noop()));
    drop(call);
    gate.open();
    wait_until(|| Arc::strong_count(&value) == 1);
    assert_eq!(*value.lock().unwrap(), 2);
    assert_eq!(block_on(spawner.shield(async { 7 })), Ok(7));
    runtime.shutdown(LIMIT).unwrap();
}

#[test]
fn panics_and_shutdown_reach_the_caller_of_a_section() {
    let runtime = runtime(1);
    let spawner = runtime.spawner();
    let error = block_on(spawner.shield(async { panic!("section") })).unwrap_err();
    assert!(error.is_panic() && error.to_string().contains("section"));
    assert_eq!(error.into_panic().downcast_ref(), Some(&"section"));
    let mut call = pin!(spawner.shield(pending::<()>()));
    assert!(is_pending(call.as_mut(), Waker::noop()));
    runtime.shutdown(LIMIT).unwrap();
    assert!(cancelled(&block_on(call)));
    assert!(cancelled(&block_on(spawner.shield(async {}))));
}

#[test]
fn detaching_handles_leave_the_task_running() {
    let runtime = runtime(1);
    let (sender, receiver) = mpsc::channel();
    let gate = Gate::default();
    let passed = gate.clone().passed();
    let mut handle = runtime
        .spawn(async move {
            passed.await;
            sender.send(5).unwrap();
        })
        .detach_on_drop();
    assert!(is_pending(Pin::new(&mut handle), Waker::noop()));
    drop(handle);
    gate.open();
    assert_eq!(receiver.recv_timeout(LIMIT), Ok(5));
    let done = runtime.spawn(async { 6 }).detach_on_drop();
    assert_eq!(block_on(done), Ok(6));
    runtime.shutdown(LIMIT).unwrap();
}

//! The limit for the tasks of a whole runtime. The rules of the places are specified in
//! room_check.rs, so this is about who takes and returns them.
use ritsu_core_proto::{
    local::spawn_local,
    room::NoRoom,
    runtime::{Builder, Runtime, Spawner},
    scope::{Limits, Scope},
    supervise::{
        add_spawned, CancellationToken, ChildSpec, Failure, Monotonic, Reason, Restart, Supervisor,
    },
    task::{Handle, JoinError},
};
use std::{
    future::{pending, poll_fn, Future},
    io,
    pin::{pin, Pin},
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc, Arc, Mutex,
    },
    task::{Context, Poll, Waker},
    thread,
    time::Duration,
};

const LONG: Duration = Duration::from_secs(if cfg!(miri) { 600 } else { 60 });

/// Ends the process instead of waiting forever.
fn with<T>(workers: usize, limit: usize, test: impl FnOnce(&Runtime) -> T) -> T {
    let (ended, wait) = mpsc::channel::<()>();
    thread::spawn(move || {
        if wait.recv_timeout(LONG) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!("no progress within {LONG:?}");
            std::process::abort();
        }
    });
    let runtime = Builder::new(workers).limit(limit).build().unwrap();
    let output = test(&runtime);
    runtime.shutdown(LONG).unwrap();
    drop(ended);
    output
}

fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

async fn value(value: u32) -> u32 {
    value
}

fn fill(runtime: &Runtime, count: usize) -> Vec<Handle<()>> {
    let tasks: Vec<_> = (0..count).map(|_| runtime.spawn(pending())).collect();
    assert!(!tasks.iter().any(Handle::is_finished));
    tasks
}

/// How many places are free, found by taking them all.
fn free(runtime: &Runtime) -> usize {
    let mut tasks = Vec::new();
    loop {
        let task = runtime.spawn(pending::<()>());
        if task.is_finished() {
            assert_eq!(runtime.block_on(task), Err(JoinError::Full));
            break;
        }
        tasks.push(task);
    }
    let count = tasks.len();
    for task in tasks {
        task.abort();
        assert_eq!(runtime.block_on(task), Err(JoinError::Cancelled));
    }
    count
}

#[test]
fn there_are_never_more_tasks_than_the_limit_and_no_place_is_lost() {
    struct Live(Arc<AtomicUsize>);
    impl Drop for Live {
        fn drop(&mut self) {
            self.0.fetch_sub(1, SeqCst);
        }
    }
    // The second limit lets each worker keep some places.
    for limit in [3, 100] {
        with(3, limit, |runtime| {
            let (live, most) = (Arc::new(AtomicUsize::new(0)), AtomicUsize::new(0));
            let full = AtomicUsize::new(0);
            thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        for round in 0..if cfg!(miri) { 20 } else { 5_000 } {
                            let count = live.clone();
                            // Counts from the first poll, which is after the place was taken.
                            let task = runtime.spawn(async move {
                                let now = count.fetch_add(1, SeqCst) + 1;
                                let _live = Live(count);
                                ritsu::coop::yield_now().await;
                                now
                            });
                            if round % 3 == 0 {
                                task.abort();
                            }
                            match runtime.block_on(task) {
                                Ok(now) => _ = most.fetch_max(now, SeqCst),
                                Err(JoinError::Full) => _ = full.fetch_add(1, SeqCst),
                                Err(error) => assert!(error.is_cancelled()),
                            }
                        }
                    });
                }
            });
            assert!(most.into_inner() <= limit);
            // Four threads have at most four tasks. Whether they ever meet at three is up to the system.
            assert!(
                limit == 3 || full.into_inner() == 0,
                "refused with free places"
            );
            assert_eq!(free(runtime), limit);
        });
    }
}

#[test]
fn abort_idle_task_drops_payload_on_owner_even_when_full() {
    struct Report(mpsc::Sender<thread::ThreadId>);
    impl Drop for Report {
        fn drop(&mut self) {
            self.0.send(thread::current().id()).unwrap();
        }
    }
    with(1, 1, |runtime| {
        let (tx, rx) = mpsc::channel();
        let guard = Report(tx.clone());
        let task = runtime.spawn(async move {
            tx.send(thread::current().id()).unwrap();
            pending::<()>().await;
            drop(guard);
        });
        let owner = rx.recv_timeout(LONG).unwrap();
        assert_eq!(
            runtime.block_on(runtime.spawn(async {})),
            Err(JoinError::Full)
        );
        task.abort();
        task.abort();
        assert_eq!(runtime.block_on(task), Err(JoinError::Cancelled));
        assert_eq!(rx.try_recv(), Ok(owner));
    });
}

#[test]
fn stale_wakes_and_abort_handles_cannot_reclaim_a_reused_seat() {
    with(1, 1, |runtime| {
        let (tx, rx) = mpsc::channel();
        let old = runtime.spawn(poll_fn(move |cx| {
            tx.send(cx.waker().clone()).unwrap();
            Poll::<()>::Pending
        }));
        let stale = rx.recv_timeout(LONG).unwrap();
        let abort = old.abort_handle();
        old.abort();
        assert_eq!(runtime.block_on(old), Err(JoinError::Cancelled));

        let (tx, rx) = mpsc::channel();
        let mut first = true;
        let next = runtime.spawn(poll_fn(move |cx| {
            if std::mem::take(&mut first) {
                tx.send(cx.waker().clone()).unwrap();
                Poll::Pending
            } else {
                Poll::Ready(7)
            }
        }));
        let current = rx.recv_timeout(LONG).unwrap();
        assert!(!stale.will_wake(&current));
        stale.wake();
        abort.abort();
        assert_eq!(
            runtime.block_on(runtime.spawn(async {})),
            Err(JoinError::Full)
        );
        current.wake();
        assert_eq!(runtime.block_on(next), Ok(7));
    });
}

#[test]
fn six_hot_peers_do_not_starve_a_new_task_or_revive_retired_wakers() {
    with(1, 7, |runtime| {
        let (tx, rx) = mpsc::channel();
        let mut peers = Vec::new();
        for _ in 0..6 {
            let mut once = Some(tx.clone());
            peers.push(runtime.spawn(poll_fn(move |cx| {
                if let Some(tx) = once.take() {
                    tx.send(()).unwrap();
                }
                cx.waker().wake_by_ref();
                Poll::<()>::Pending
            })));
        }
        for _ in 0..6 {
            rx.recv_timeout(LONG).unwrap();
        }
        let mut stale: Option<Waker> = None;
        for generation in 0..if cfg!(miri) { 4 } else { 64 } {
            let (tx, rx) = mpsc::channel();
            let (unlock, gate) = mpsc::channel();
            let mut first = true;
            let task = runtime.spawn(poll_fn(move |cx| {
                if std::mem::take(&mut first) {
                    tx.send(cx.waker().clone()).unwrap();
                    gate.recv_timeout(LONG).unwrap();
                    Poll::Pending
                } else {
                    cx.waker().wake_by_ref();
                    Poll::Ready(generation)
                }
            }));
            let wake = rx.recv_timeout(LONG).unwrap();
            if let Some(previous) = stale.replace(wake.clone()) {
                previous.wake();
            }
            if generation % 4 != 0 {
                wake.wake_by_ref();
            }
            let expected = if generation % 2 == 0 {
                task.abort();
                task.abort();
                Err(JoinError::Cancelled)
            } else {
                wake.wake();
                Ok(generation)
            };
            unlock.send(()).unwrap();
            assert_eq!(runtime.block_on(task), expected);
        }
        stale.unwrap().wake();
        for peer in peers {
            peer.abort();
            assert_eq!(runtime.block_on(peer), Err(JoinError::Cancelled));
        }
    });
}

#[test]
fn whoever_has_seen_the_end_of_a_task_finds_its_place() {
    with(2, 1, |runtime| {
        for round in 0..if cfg!(miri) { 10 } else { 2_000 } {
            assert_eq!(
                runtime.block_on(runtime.spawn(async move { round })),
                Ok(round)
            );
        }
    });
}

#[test]
fn a_task_without_a_place_is_dropped_or_comes_back() {
    with(2, 2, |runtime| {
        let held = fill(runtime, 2);
        let marker = Arc::new(());
        let inside = marker.clone();
        let task = runtime.spawn(async move { drop(inside) });
        assert_eq!(Arc::strong_count(&marker), 1);
        assert_eq!(runtime.block_on(task), Err(JoinError::Full));

        // The place in the scope goes back as well.
        let limits = Limits {
            tasks: Some(1),
            ..Limits::default()
        };
        let scope = Scope::new(runtime.spawner(), limits);
        for _ in 0..3 {
            let back = scope.try_spawn(async { 7 }).unwrap_err().0;
            assert_eq!(runtime.block_on(back), 7);
            assert_eq!(scope.used().tasks, Some(0));
        }
        drop(held);
    });
}

#[test]
fn waiting_spawns_are_served_in_order_and_pass_a_place_on() {
    with(2, 1, |runtime| {
        let held = fill(runtime, 1);
        let spawner = runtime.spawner();
        let mut first = Box::pin(spawner.spawn_wait(value(1)));
        let mut second = Box::pin(spawner.spawn_wait(value(2)));
        let mut third = Box::pin(spawner.spawn_wait(value(3)));
        for wait in [&mut first, &mut second, &mut third] {
            assert!(poll(wait.as_mut()).is_pending());
        }
        // Cancelled while it waits, and after it was given the place.
        drop(first);
        let task = held.into_iter().next().unwrap();
        task.abort();
        assert_eq!(runtime.block_on(task), Err(JoinError::Cancelled));
        assert!(poll(third.as_mut()).is_pending());
        assert!(
            runtime.spawn(async {}).is_finished(),
            "a later call passed the line"
        );
        drop(second);
        let task = runtime.block_on(third);
        assert_eq!(runtime.block_on(task), Ok(3));
        assert_eq!(free(runtime), 1);
    });
}

#[test]
fn a_scope_that_ends_ends_the_wait_for_the_runtime() {
    with(2, 1, |runtime| {
        let held = fill(runtime, 1);
        for (tasks, time) in [(Some(2), None), (Some(2), Some(5)), (None, Some(5))] {
            let time = time.map(Duration::from_millis);
            let limits = Limits {
                tasks,
                time,
                ..Limits::default()
            };
            let scope = Scope::new(runtime.spawner(), limits);
            let mut wait = Box::pin(scope.reserve());
            if time.is_none() {
                assert!(poll(wait.as_mut()).is_pending());
                assert_eq!(scope.used().tasks, Some(1));
                let ender = scope.clone();
                thread::scope(|threads| {
                    threads.spawn(move || ender.close());
                    assert_eq!(runtime.block_on(wait).err(), Some(NoRoom::Closed));
                });
            } else {
                assert_eq!(runtime.block_on(wait).err(), Some(NoRoom::Late));
            }
            assert_eq!(scope.used().tasks, tasks.map(|_| 0));
        }
        drop(held);
    });
    // A wait that is dropped gives the place in the scope back.
    with(2, 1, |runtime| {
        let held = fill(runtime, 1);
        let limits = Limits {
            tasks: Some(2),
            ..Limits::default()
        };
        let scope = Scope::new(runtime.spawner(), limits);
        let mut wait = Box::pin(scope.reserve());
        assert!(poll(wait.as_mut()).is_pending());
        drop(wait);
        assert_eq!(scope.used().tasks, Some(0));
        drop(held);
        // A permit has both.
        let permit = runtime.block_on(scope.reserve()).unwrap();
        assert!(runtime.spawn(async {}).is_finished());
        drop(permit);
        assert_eq!((scope.used().tasks, free(runtime)), (Some(0), 1));
    });
}

#[test]
fn the_end_of_the_runtime_ends_every_wait() {
    let runtime = Builder::new(1).limit(1).build().unwrap();
    let _held = fill(&runtime, 1);
    let spawner = runtime.spawner();
    let mut wait = pin!(spawner.spawn_wait(async {}));
    assert!(poll(wait.as_mut()).is_pending());
    runtime.shutdown(LONG).unwrap();
    let other = Builder::new(1).build().unwrap();
    let task = other.block_on(wait);
    assert_eq!(other.block_on(task), Err(JoinError::Closed));
    assert_eq!(
        other.block_on(spawner.spawn(async {})),
        Err(JoinError::Closed)
    );
}

#[test]
fn the_end_of_a_scope_stops_all_its_tasks_in_a_full_runtime() {
    // More than one portion, so that a task of the runtime does the rest. It needs no place.
    let all = if cfg!(miri) { 70 } else { 200 };
    with(2, all, |runtime| {
        let time = Some(Duration::from_millis(20));
        let limits = Limits {
            time,
            ..Limits::default()
        };
        let scope = Scope::new(runtime.spawner(), limits);
        let mut tasks = Vec::new();
        while let Ok(task) = scope.try_spawn(pending::<()>()) {
            tasks.push(task);
            if tasks.len() == all {
                break;
            }
        }
        for task in tasks {
            assert_eq!(runtime.block_on(task), Err(JoinError::Late));
        }
        assert_eq!(free(runtime), all);
    });
}

#[test]
fn local_tasks_need_no_place() {
    with(1, 1, |runtime| {
        let (sender, results) = mpsc::channel();
        let task = runtime.spawn(async move {
            for number in 0..5 {
                let sender = sender.clone();
                spawn_local(async move { sender.send(number).unwrap() }).detach();
            }
            let child = Spawner::current().unwrap().spawn(async {});
            child.await
        });
        assert_eq!(runtime.block_on(task), Ok(Err(JoinError::Full)));
        assert_eq!(results.iter().sum::<u32>(), 10);
    });
}

/// Each try is an error, so the policy of the child decides. Without a limit it is tried again after
/// each pause, as every child that fails.
#[test]
fn a_child_that_finds_no_place_fails_and_can_be_tried_again() {
    with(2, 1, |runtime| {
        for gives_up in [true, false] {
            let held = fill(runtime, 1);
            let stop = CancellationToken::new();
            let group = Supervisor::<io::Error, _>::with_clock(stop, Monotonic::default());
            let mut spec = ChildSpec::new(Restart::OnFailure);
            spec.backoff.initial = Duration::from_millis(1);
            if gives_up {
                spec = spec.give_up_after(3, LONG);
            }
            let tries = Arc::new(AtomicUsize::new(0));
            let (seen, held) = (tries.clone(), Mutex::new(Some(held)));
            add_spawned(&group.handle(), spec, &runtime.spawner(), move |_| {
                if seen.fetch_add(1, SeqCst) == 5 {
                    // The place is free from now on, and a later try gets it.
                    drop(held.lock().unwrap().take());
                }
                async { Ok(()) }
            })
            .unwrap();
            let report = runtime.block_on(group.run()).remove(0).1;
            if gives_up {
                assert_eq!((report.reason, tries.load(SeqCst)), (Reason::Exhausted, 4));
                assert!(matches!(report.last, Some(Err(Failure::Error(_)))));
            } else {
                assert_eq!(report.reason, Reason::Completed);
                assert!(tries.load(SeqCst) >= 6);
            }
            while free(runtime) == 0 {
                thread::yield_now();
            }
        }
    });
}

#[test]
fn a_builder_refuses_what_cannot_run() {
    let builders = [
        Builder::new(0),
        Builder::new(65),
        Builder::new(1).limit(0),
        Builder::new(1).thread_name("a\0b"),
    ];
    for builder in builders {
        let error = builder.build().err().expect("this cannot run");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
    // 64 threads take minutes in Miri.
    let workers = if cfg!(miri) { 4 } else { 64 };
    let runtime = Builder::new(workers).build().unwrap();
    runtime.block_on(runtime.spawn(async {})).unwrap();
}

#[test]
fn threads_have_the_name_of_their_runtime() {
    let name = || std::thread::current().name().map(str::to_owned);
    for (builder, name_of_worker) in [
        (Builder::new(1), "ritsu-proto-0"),
        (Builder::new(1).thread_name("mail"), "mail-0"),
    ] {
        let runtime = builder.build().unwrap();
        let found = runtime.block_on(runtime.spawn(async move { name() }));
        assert_eq!(found.unwrap().as_deref(), Some(name_of_worker));
    }
}

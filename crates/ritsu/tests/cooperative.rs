use ritsu::{
    coop::{checkpoint, yield_now, DEFAULT_BUDGET},
    Cancelled, LocalExecutor, Runtime,
};
use std::{cell::Cell, future::pending, rc::Rc};

#[test]
fn cooperative_root_allows_peer_and_restores_quota() {
    let ex = LocalExecutor::new();
    let flag = Rc::new(Cell::new(false));
    let peer = flag.clone();
    ex.spawn_local(async move {
        peer.set(true);
    })
    .detach();
    ex.run_until(async {
        for _ in 0..DEFAULT_BUDGET {
            checkpoint().await;
        }
        assert!(!flag.get());
        checkpoint().await;
        assert!(flag.get());
    });
}

#[test]
fn abort_after_exhaustion_returns_slot_once() {
    let ex = LocalExecutor::new();
    let job = ex.spawn_local(async {
        for _ in 0..=DEFAULT_BUDGET {
            checkpoint().await;
        }
        panic!("aborted task resumed");
    });
    assert!(ex.tick());
    job.abort();
    assert_eq!(ex.run_until(job), Err(Cancelled));
    assert!(!ex.tick());
}

#[test]
fn independent_abort_and_ready_order_survive_reuse() {
    let rt = Runtime::new(1, 4).unwrap();
    let mut group = rt.join_set();
    let ex = LocalExecutor::new();
    let a = group.spawn(pending::<usize>()).unwrap();
    let cancel = group.abort_handle(a).unwrap();
    let b = group
        .spawn(async {
            yield_now().await;
            7
        })
        .unwrap();
    assert_eq!(ex.run_until(group.join_next()), Some((b, Ok(7))));
    assert!(group.abort_handle(b).is_none());
    std::thread::spawn(move || cancel.abort()).join().unwrap();
    assert_eq!(
        ex.run_until(group.join_next()),
        Some((a, Err(Cancelled.into())))
    );
    let next = group.spawn(async { 11 }).unwrap();
    assert_ne!(next, a);
    assert!(group.abort_handle(a).is_none());
    assert_eq!(ex.run_until(group.join_next()), Some((next, Ok(11))));
    assert!(ex.run_until(group.join_next()).is_none());
}

#[test]
fn a_split_abort_handle_does_not_keep_an_abandoned_job_alive() {
    let rt = Runtime::new(1, 1).unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let job = rt
        .spawn(async move {
            let _tx = tx;
            pending::<()>().await;
        })
        .unwrap();
    let cancel = job.abort_handle();
    drop(job);
    assert!(matches!(
        rx.recv_timeout(std::time::Duration::from_secs(2)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    ));
    cancel.abort();
}

#[test]
fn always_ready_channel_yields_before_consuming_next_value() {
    let ex = LocalExecutor::new();
    let (tx, rx) = ritsu::channel::unbounded();
    for i in 0..=DEFAULT_BUDGET {
        tx.try_send(i).unwrap();
    }
    let peer = rx.clone();
    ex.run_until(async {
        let other = ex.spawn_local(async move { peer.try_recv().unwrap() });
        for i in 0..DEFAULT_BUDGET {
            assert_eq!(rx.recv().await.unwrap(), i);
        }
        drop(tx);
        assert!(rx.recv().await.is_err());
        assert_eq!(other.await, Ok(DEFAULT_BUDGET));
    });
}

#[test]
fn abandoning_join_next_keeps_task_and_cancellation_right() {
    use std::{
        future::Future,
        task::{Context, Waker},
    };
    let rt = ritsu::Runtime::new(2, 4).unwrap();
    let mut group = rt.join_set();
    let id = group.spawn(pending::<usize>()).unwrap();
    {
        let mut join = std::pin::pin!(group.join_next());
        assert!(join
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    assert_eq!(group.len(), 1);
    group.abort_handle(id).unwrap().abort();
    let ex = LocalExecutor::new();
    assert_eq!(
        ex.run_until(group.join_next()),
        Some((id, Err(Cancelled.into())))
    );
    assert!(group.is_empty());
    rt.shutdown();
}

#[test]
fn an_unconstrained_probe_ignores_and_preserves_the_budget() {
    use ritsu::coop::{checkpoint, unconstrained, DEFAULT_BUDGET};
    use std::{
        future::{poll_fn, Future},
        pin::pin,
    };
    let run = async {
        let mut spent = pin!(async {
            for _ in 0..DEFAULT_BUDGET {
                checkpoint().await;
            }
            // Every unit is gone. The probe still completes in this poll.
            unconstrained(async {
                for _ in 0..3 * DEFAULT_BUDGET {
                    checkpoint().await;
                }
            })
            .await;
            checkpoint().await;
        });
        let mut polls = 0;
        poll_fn(|cx| {
            polls += 1;
            spent.as_mut().poll(cx)
        })
        .await;
        polls
    };
    assert_eq!(ritsu::LocalExecutor::new().run_until(run), 2);
}

mod metered {
    use ritsu::{
        channel::oneshot,
        coop::DEFAULT_BUDGET,
        future::race,
        internal::mailbox,
        sync::{CancellationToken, Mutex, Notify, RwLock, Semaphore},
        time::{timeout, Elapsed},
        LocalExecutor,
    };
    use std::{
        cell::Cell,
        future::{poll_fn, Future},
        pin::pin,
        task::Poll,
        time::Duration,
    };

    // The operation never waits. Without a budget one poll runs it forever.
    // Bound that case so an unfixed runtime fails instead of hanging.
    fn yields<F: Future<Output = ()>>(mut operation: impl FnMut() -> F) {
        let count = Cell::new(0u32);
        let polls = Cell::new(0u32);
        LocalExecutor::new().run_until(async {
            let mut busy = pin!(async {
                while count.get() < 10 * DEFAULT_BUDGET {
                    operation().await;
                    count.set(count.get() + 1);
                }
            });
            poll_fn(|cx| {
                polls.set(polls.get() + 1);
                busy.as_mut().poll(cx)
            })
            .await
        });
        assert!(polls.get() >= 10, "only {} polls", polls.get());
    }

    #[test]
    fn uncontended_primitives_yield_within_a_poll() {
        let lock = Mutex::new(());
        yields(|| async { drop(lock.lock().await) });
        let lock = RwLock::new(());
        yields(|| async { drop(lock.read().await) });
        yields(|| async { drop(lock.write().await) });
        assert!(lock.try_write().is_some());
        let permits = Semaphore::new(2);
        yields(|| async { drop(permits.acquire().await) });
        assert_eq!(permits.available_permits(), 2);
        let notify = Notify::new();
        yields(|| async {
            notify.notify_one();
            notify.notified().await;
        });
        yields(|| async {
            let (tx, rx) = oneshot::channel();
            tx.send(7).unwrap();
            assert_eq!(rx.await, Ok(7));
        });
    }

    #[test]
    fn mailbox_yields_and_keeps_every_value() {
        let (tx, mut rx) = mailbox::channel();
        let mut polls = 0;
        LocalExecutor::new().run_until(async {
            let mut busy = pin!(async {
                for n in 0..10 * DEFAULT_BUDGET {
                    assert!(tx.send(n).await.is_ok());
                    assert!(
                        matches!(rx.recv().await, v if format!("{v:?}").contains(&n.to_string()))
                    );
                }
            });
            poll_fn(|cx| {
                polls += 1;
                busy.as_mut().poll(cx)
            })
            .await
        });
        assert!(polls >= 20, "only {polls} polls");
    }

    #[test]
    fn a_timeout_interrupts_a_busy_lock_loop() {
        let lock = Mutex::new(0u64);
        let start = std::time::Instant::now();
        let result = LocalExecutor::new().run_until(timeout(Duration::from_millis(5), async {
            while start.elapsed() < Duration::from_secs(20) {
                *lock.lock().await += 1;
            }
        }));
        assert_eq!(result, Err(Elapsed));
        assert!(lock.try_lock().is_some());
    }

    #[test]
    fn blocked_locks_join_the_fifo_on_the_first_exhausted_poll() {
        let mutex = Mutex::new(());
        let writer = RwLock::new(());
        let held = mutex.try_lock().unwrap();
        let exclusive = writer.try_write().unwrap();
        let mut first = pin!(mutex.lock());
        let mut reader = pin!(writer.read());
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        LocalExecutor::new().run_until(async {
            for _ in 0..DEFAULT_BUDGET {
                ritsu::coop::checkpoint().await;
            }
            assert!(first.as_mut().poll(&mut cx).is_pending());
            assert!(reader.as_mut().poll(&mut cx).is_pending());
        });
        let mut second = pin!(mutex.lock());
        let mut later = pin!(writer.write());
        assert!(second.as_mut().poll(&mut cx).is_pending());
        assert!(later.as_mut().poll(&mut cx).is_pending());
        drop(held);
        drop(exclusive);
        assert!(second.as_mut().poll(&mut cx).is_pending());
        assert!(later.as_mut().poll(&mut cx).is_pending());
        assert!(first.as_mut().poll(&mut cx).is_ready());
        assert!(reader.as_mut().poll(&mut cx).is_ready());
        assert!(second.as_mut().poll(&mut cx).is_ready());
        assert!(later.as_mut().poll(&mut cx).is_ready());
    }

    #[test]
    fn yielding_takes_nothing_and_a_granted_waiter_is_not_delayed() {
        let permits = Semaphore::new(1);
        let lock = Mutex::new(());
        let (tx, rx) = oneshot::channel();
        tx.send(5).unwrap();
        LocalExecutor::new().run_until(async {
            let held = permits.acquire().await;
            let guard = lock.lock().await;
            let mut queued = pin!(permits.acquire());
            let mut waiting = pin!(lock.lock());
            let mut rx = pin!(rx);
            let mut held = Some((held, guard));
            poll_fn(|cx| {
                if let Some(owned) = held.take() {
                    assert!(queued.as_mut().poll(cx).is_pending());
                    assert!(waiting.as_mut().poll(cx).is_pending());
                    drop(owned);
                    let mut spent = 0;
                    while pin!(ritsu::coop::checkpoint()).poll(cx).is_ready() {
                        spent += 1;
                        assert!(spent <= DEFAULT_BUDGET);
                    }
                    // Both were granted before, so both complete now.
                    assert!(queued.as_mut().poll(cx).is_ready());
                    assert!(waiting.as_mut().poll(cx).is_ready());
                    assert_eq!(permits.available_permits(), 1);
                    // New work yields and leaves everything in place.
                    assert!(pin!(permits.acquire()).poll(cx).is_pending());
                    assert!(pin!(lock.lock()).poll(cx).is_pending());
                    assert!(rx.as_mut().poll(cx).is_pending());
                    assert_eq!(permits.available_permits(), 1);
                    assert!(lock.try_lock().is_some());
                    return Poll::Pending;
                }
                assert_eq!(rx.as_mut().poll(cx), Poll::Ready(Ok(5)));
                Poll::Ready(())
            })
            .await;
        });
    }

    #[test]
    fn many_idle_receivers_do_not_starve_the_last_one() {
        let (senders, mut receivers): (Vec<_>, Vec<_>) =
            (0..500).map(|_| oneshot::channel::<usize>()).unzip();
        let mut senders = senders.into_iter().map(Some).collect::<Vec<_>>();
        let mut polls = 0;
        LocalExecutor::new().run_until(poll_fn(|cx| {
            polls += 1;
            assert!(polls < 10, "busy polling");
            let mut done = false;
            for rx in &mut receivers {
                done |= std::pin::Pin::new(rx).poll(cx) == Poll::Ready(Ok(499));
            }
            if let Some(tx) = senders[499].take() {
                tx.send(499).unwrap();
            }
            if done {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        }));
        assert!(polls <= 3);
    }

    #[test]
    fn an_idle_receiver_without_budget_registers_and_does_not_spin() {
        #[derive(Default)]
        struct Count(std::sync::atomic::AtomicUsize);
        impl std::task::Wake for Count {
            fn wake(self: std::sync::Arc<Self>) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let counts = [(); 2].map(|_| std::sync::Arc::new(Count::default()));
        let seen = |i: usize| counts[i].0.load(std::sync::atomic::Ordering::Relaxed);
        let (tx, mut rx) = oneshot::channel();
        LocalExecutor::new().run_until(poll_fn(|cx| {
            let mut poll = |i: usize| {
                let waker = std::task::Waker::from(counts[i].clone());
                let mut cx = std::task::Context::from_waker(&waker);
                std::pin::Pin::new(&mut rx).poll(&mut cx).is_pending()
            };
            assert!(poll(0));
            while pin!(ritsu::coop::checkpoint()).poll(cx).is_ready() {}
            assert!(poll(1));
            Poll::Ready(())
        }));
        assert_eq!((seen(0), seen(1)), (0, 0));
        tx.send(1).unwrap();
        // Only the waker of the latest poll is told.
        assert_eq!((seen(0), seen(1)), (0, 1));
    }

    #[test]
    fn cancellation_stays_responsive_beside_a_busy_future() {
        let lock = Mutex::new(());
        let stop = CancellationToken::new();
        let rounds = Cell::new(0);
        LocalExecutor::new().run_until(race(
            async {
                loop {
                    drop(lock.lock().await);
                    rounds.set(rounds.get() + 1);
                    if rounds.get() == 1_000 {
                        stop.cancel();
                    }
                    assert!(rounds.get() < 10_000);
                }
            },
            stop.cancelled(),
        ));
    }
}

#[cfg(panic = "unwind")]
#[test]
fn unwinding_an_unconstrained_poll_restores_the_enclosing_exhausted_budget() {
    use std::{
        future::Future,
        panic::{catch_unwind, AssertUnwindSafe},
        pin::pin,
        task::{Context, Waker},
    };

    LocalExecutor::new().run_until(async {
        for _ in 0..DEFAULT_BUDGET {
            checkpoint().await;
        }
        let mut cx = Context::from_waker(Waker::noop());
        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut nested = pin!(ritsu::coop::unconstrained(async {
                checkpoint().await;
                panic!("unwind through the budget guard");
            }));
            nested.as_mut().poll(&mut cx)
        }));
        assert!(result.is_err());
        assert!(pin!(checkpoint()).as_mut().poll(&mut cx).is_pending());
    });
}

#[test]
fn a_look_ends_with_its_poll() {
    use ritsu::{coop::look, internal::budget::looks};
    assert!(!looks());
    look(|| {
        look(|| assert!(looks()));
        assert!(looks(), "the outer look continues");
    });
    assert!(!looks());
    assert!(std::panic::catch_unwind(|| look(|| panic!("inside a look"))).is_err());
    assert!(!looks(), "a panic ends the look");
    look(|| std::thread::spawn(|| assert!(!looks())).join().unwrap());
}

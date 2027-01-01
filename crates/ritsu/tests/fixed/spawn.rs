use super::*;

/// Present core only: a vacancy selects the general and one worker's wait line.
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
#[test]
fn a_slot_wakes_only_waiters_able_to_use_it() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(2, 1).unwrap();
            let spawner = rt.spawner();
            let ex = LocalExecutor::new();
            // Occupied but idle, so nothing is left to steal.
            let hold = |id| {
                let (started, wait) = mpsc::channel();
                let task = spawner.spawn_on(id, async move {
                    started.send(()).unwrap();
                    pending::<()>().await;
                });
                wait.recv_timeout(LIMIT).unwrap();
                task.unwrap()
            };
            let release = |task: ritsu::runtime::RemoteTask<()>| {
                task.abort();
                assert!(ex.run_until(task).unwrap_err().is_cancelled());
            };
            let mut held = [Some(hold(0)), Some(hold(1))];
            let marker = Arc::new(());
            let parents: [Arc<Parent>; 4] = Default::default();
            let wakes = || parents.each_ref().map(|p| p.wakes());
            let mut fixed = [0, 1].map(|id| Box::pin(spawner.spawn_on_wait(id, job(&marker))));
            let mut preferred = Box::pin(spawner.spawn_preferred_wait(1, job(&marker)));
            let mut any = Box::pin(spawner.spawn_wait(job(&marker)));
            for (wait, parent) in fixed.iter_mut().zip(&parents) {
                assert!(parent.poll(wait.as_mut()).is_pending());
            }
            assert!(parents[2].poll(preferred.as_mut()).is_pending());
            assert!(parents[3].poll(any.as_mut()).is_pending());

            // Both kinds of waiter hear of the slot, but not the other worker.
            release(held[1].take().unwrap());
            eventually(wakes, [0, 1, 0, 1]);
            // The loser keeps its place and is told again.
            held[1] = Some(hold(1));
            assert!(parents[1].poll(fixed[1].as_mut()).is_pending());
            assert!(parents[3].poll(any.as_mut()).is_pending());
            release(held[1].take().unwrap());
            eventually(wakes, [0, 2, 0, 2]);
            // A departing waiter passes the slot on within its line.
            let [zero, one] = fixed;
            drop(one);
            eventually(wakes, [0, 2, 1, 2]);
            let Poll::Ready(task) = parents[2].poll(preferred.as_mut()) else {
                panic!("a free slot was refused");
            };
            drop(ex.run_until(task.unwrap()).unwrap());
            drop((any, preferred));

            // Shutdown answers waiters of either kind.
            rt.shutdown();
            eventually(|| parents[0].wakes(), 1);
            let error = ex.run_until(zero).unwrap_err();
            recover_closed(error);
            assert_eq!(Arc::strong_count(&marker), 1);
        }
    });
}

/// Present core only: reenter the pinned wait line before its owner dispatches.
#[test]
fn pinned_reentry_can_cancel_before_the_owner_dispatches() {
    bounded(|| {
        for start in runtimes::ALL {
            let rt = start(1, 1).unwrap();
            let held = Held::new(&rt);
            let spawner = rt.spawner();
            let marker = Arc::new(());
            let captured = marker.clone();
            let polls = Arc::<AtomicUsize>::default();
            let called = polls.clone();
            let mut first = Box::pin(async move {
                spawner
                    .spawn_on_wait(0, async move {
                        drop(captured);
                        called.fetch_add(1, Ordering::SeqCst);
                    })
                    .await
            });
            let repoll = Arc::new(Repoll(std::sync::Mutex::new(None)));
            let wake = Waker::from(repoll.clone());
            assert!(first
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
            let spawner = rt.spawner();
            let mut second = std::pin::pin!(spawner.spawn_on_wait(0, async { 73 }));
            let later = Arc::<Parent>::default();
            assert!(later.poll(second.as_mut()).is_pending());

            let (sent, delivered) = mpsc::channel();
            let replacement = Arc::<Parent>::default();
            let registered = replacement.clone();
            *repoll.0.lock().unwrap() = Some(Box::new(move || {
                let Poll::Ready(Ok(task)) = registered.poll(first.as_mut()) else {
                    panic!("the returned credit must admit the pinned job");
                };
                task.abort();
                sent.send(task).unwrap();
            }));
            held.finish();
            let task = delivered.recv_timeout(LIMIT).unwrap();
            assert!(rt.block_on(task).unwrap_err().is_cancelled());
            assert_eq!(Arc::strong_count(&marker), 1);
            assert_eq!(polls.load(Ordering::SeqCst), 0);
            eventually(|| replacement.wakes(), 0);
            eventually(|| later.wakes(), 1);
            let successor = rt.block_on(second).unwrap();
            assert_eq!(rt.block_on(successor).unwrap(), 73);
        }
    });
}

/// Present core only: a burst must refill both the general and the pinned line.
#[test]
fn repeated_return_bursts_refill_both_lines_without_releasing_the_survivor() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(1, 3).unwrap();
            let spawner = rt.spawner();
            let survivor = spawner.spawn_on(0, pending::<()>()).unwrap();
            for _ in 0..3 {
                let held = Held::new(&rt);
                let victim = spawner.spawn_on(0, pending::<()>()).unwrap();
                let stale = victim.abort_handle();
                let any = Arc::<Parent>::default();
                let fixed = Arc::<Parent>::default();
                let mut general = std::pin::pin!(spawner.spawn_wait(pending::<()>()));
                let mut pinned = std::pin::pin!(spawner.spawn_on_wait(0, pending::<()>()));
                assert!(any.poll(general.as_mut()).is_pending());
                assert!(fixed.poll(pinned.as_mut()).is_pending());

                // Let both reservations return before either waiter scans.
                victim.abort();
                held.finish();
                assert!(rt.block_on(victim).unwrap_err().is_cancelled());
                eventually(|| (any.wakes(), fixed.wakes()), (1, 1));
                let Poll::Ready(Ok(first)) = any.poll(general.as_mut()) else {
                    panic!("missing returned slot");
                };
                let Poll::Ready(Ok(second)) = fixed.poll(pinned.as_mut()) else {
                    panic!("missing second returned slot");
                };
                stale.abort();
                assert_eq!(spawner.outstanding_on(0), Some(3));
                let rejected = spawner.spawn_on(0, pending::<()>()).unwrap_err();
                assert!(rejected.is_full());
                first.abort();
                second.abort();
                assert!(rt.block_on(first).unwrap_err().is_cancelled());
                assert!(rt.block_on(second).unwrap_err().is_cancelled());
                assert_eq!(spawner.outstanding_on(0), Some(1));
            }
            survivor.abort();
            assert!(rt.block_on(survivor).unwrap_err().is_cancelled());
            assert_eq!(spawner.outstanding_on(0), Some(0));
        }
    });
}

#[path = "support/runtimes.rs"]
mod runtimes;
use ritsu::{runtime::JoinKey, Cancelled, LocalExecutor, Runtime};
use std::{
    future::{pending, Future},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
};

#[derive(Default)]
struct Counter(AtomicUsize);
impl Wake for Counter {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn pools() -> Vec<Runtime> {
    runtimes::DEFAULT_DRIVER
        .iter()
        .map(|start| start(2, 8).unwrap())
        .collect()
}

#[test]
fn root_and_join_set_child_recognize_their_own_waker_clones() {
    async fn wakes_from_clone() {
        let mut notified = false;
        std::future::poll_fn(|cx| {
            if notified {
                return std::task::Poll::Ready(());
            }
            let original = cx.waker();
            let cloned = original.clone();
            assert_eq!(original.data(), cloned.data());
            // Miri can give a cloned std waker a different vtable address.
            if !cfg!(miri) {
                assert!(original.will_wake(&cloned));
            }
            notified = true;
            cloned.wake();
            std::task::Poll::Pending
        })
        .await
    }
    for rt in pools() {
        rt.block_on(wakes_from_clone());
        let mut set = rt.join_set();
        let key = set.spawn(wakes_from_clone()).unwrap();
        assert_eq!(rt.block_on(set.join_next()), Some((key, Ok(()))));
    }
}

#[test]
fn abandoned_join_removes_parent_then_abort_retains_key() {
    for rt in pools() {
        let ex = LocalExecutor::new();
        let mut set = rt.join_set();
        let keys: Vec<JoinKey> = (0..8)
            .map(|_| set.spawn(pending::<usize>()).unwrap())
            .collect();
        let one = Arc::new(Counter::default());
        let two = Arc::new(Counter::default());
        {
            let mut wait = std::pin::pin!(set.join_next());
            let first = Waker::from(one.clone());
            let second = Waker::from(two.clone());
            assert!(wait
                .as_mut()
                .poll(&mut Context::from_waker(&first))
                .is_pending());
            assert_eq!(Arc::strong_count(&one), 3);
            assert!(wait
                .as_mut()
                .poll(&mut Context::from_waker(&second))
                .is_pending());
            assert_eq!(Arc::strong_count(&one), 2);
            assert_eq!(Arc::strong_count(&two), 3);
        }
        assert_eq!(Arc::strong_count(&one), 1);
        assert_eq!(Arc::strong_count(&two), 1);
        assert_eq!(set.len(), keys.len());
        for (remaining, key) in keys.into_iter().enumerate().rev() {
            set.abort_handle(key).unwrap().abort();
            assert_eq!(
                ex.run_until(set.join_next()),
                Some((key, Err(Cancelled.into())))
            );
            assert_eq!(set.len(), remaining);
            assert!(set.abort_handle(key).is_none());
            let fresh = set.spawn(async { 42 }).unwrap();
            assert_ne!(key, fresh);
            assert!(set.abort_handle(key).is_none());
            assert_eq!(ex.run_until(set.join_next()), Some((fresh, Ok(42))));
        }
        assert_eq!(
            one.0.load(Ordering::Relaxed) + two.0.load(Ordering::Relaxed),
            0
        );
        rt.shutdown();
    }
}

#[test]
fn abort_all_and_shutdown_deliver_each_member_once() {
    for rt in pools() {
        let ex = LocalExecutor::new();
        let mut set = rt.join_set();
        let mut keys: Vec<_> = (0..8)
            .map(|_| set.spawn(pending::<usize>()).unwrap())
            .collect();
        {
            let mut wait = std::pin::pin!(set.join_next());
            assert!(wait
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
        }
        set.abort_all();
        rt.shutdown();
        while let Some((key, value)) = ex.run_until(set.join_next()) {
            assert_eq!(value, Err(Cancelled.into()));
            let pos = keys.iter().position(|k| *k == key).unwrap();
            keys.swap_remove(pos);
        }
        assert!(keys.is_empty());
    }
}

#[test]
fn budget_yield_does_not_remove_a_key_before_poll() {
    let rt = runtimes::new(1, 256).unwrap();
    let mut set = rt.join_set();
    let mut keys: Vec<_> = (0..193)
        .map(|_| set.spawn(pending::<()>()).unwrap())
        .collect();
    let ex = LocalExecutor::new();
    ex.run_until(async {
        let mut wait = std::pin::pin!(set.join_next());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    });
    assert_eq!(set.len(), keys.len());
    set.abort_all();
    ex.run_until(async {
        while let Some((key, value)) = set.join_next().await {
            assert_eq!(value, Err(Cancelled.into()));
            let pos = keys.iter().position(|k| *k == key).unwrap();
            keys.swap_remove(pos);
        }
    });
    assert!(keys.is_empty());
}

#[test]
fn abandoned_ordered_wait_keeps_front_and_releases_parent() {
    for rt in pools() {
        let ex = LocalExecutor::new();
        let mut group = rt.group();
        group.spawn(pending::<usize>()).unwrap();
        group.spawn(async { 42 }).unwrap();
        let parent = Arc::new(Counter::default());
        {
            let mut wait = std::pin::pin!(group.join_next());
            let waker = Waker::from(parent.clone());
            assert!(wait
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            assert_eq!(Arc::strong_count(&parent), 3);
        }
        assert_eq!(Arc::strong_count(&parent), 1);
        assert_eq!(group.len(), 2);
        group.abort_all();
        assert_eq!(ex.run_until(group.join_next()), Some(Err(Cancelled.into())));
        assert_eq!(parent.0.load(Ordering::Relaxed), 0);
        assert_eq!(group.len(), 1);
        group.spawn(async { 7 }).unwrap();
        assert!(matches!(
            ex.run_until(group.join_next()),
            Some(Ok(42) | Err(_))
        ));
        assert_eq!(ex.run_until(group.join_all()), vec![Ok(7)]);
    }
}

#[test]
fn already_completed_ordered_group_yields_before_next_child() {
    use std::{cell::Cell, rc::Rc};
    let count = ritsu::coop::DEFAULT_BUDGET as usize;
    let rt = runtimes::new(1, count + 2).unwrap();
    let mut group = rt.group();
    for i in 0..=count {
        group.spawn(async move { i }).unwrap();
    }
    let ex = LocalExecutor::new();
    // Shutdown joins every worker. Even cancelled children have final results.
    rt.shutdown();
    let flag = Rc::new(Cell::new(false));
    let peer = flag.clone();
    ex.spawn_local(async move { peer.set(true) }).detach();
    ex.run_until(async {
        for i in 0..count {
            let result = group.join_next().await.unwrap();
            assert!(result == Ok(i) || result == Err(Cancelled.into()));
        }
        assert_eq!(group.len(), 1);
        assert!(!flag.get());
        assert!(group.join_next().await.is_some());
        assert!(flag.get());
        assert!(group.is_empty());
        assert!(group.join_next().await.is_none());
    });
}

#[test]
fn compact_abort_handles_cancel_only_their_original_generation() {
    for rt in pools() {
        let ex = LocalExecutor::new();
        let mut set = rt.join_set();
        let key = set.spawn(pending::<usize>()).unwrap();
        let compact = set.compact_abort_handle(key).unwrap();
        let mut next = Box::pin(set.join_next());
        assert!(next
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        drop(next);
        set.compact_abort_handle(key).unwrap().abort();
        assert_eq!(
            ex.run_until(set.join_next()),
            Some((key, Err(Cancelled.into())))
        );
        assert!(set.compact_abort_handle(key).is_none());
        let current = set.spawn(async { 42 }).unwrap();
        compact.abort();
        assert_eq!(ex.run_until(set.join_next()), Some((current, Ok(42))));

        let mut job = rt.spawn(pending::<()>()).unwrap();
        let direct = job.abort_handle();
        let relay = job.compact_abort_handle();
        direct.abort();
        assert_eq!(ex.run_until(&mut job), Err(Cancelled.into()));
        job.compact_abort_handle().abort();
        relay.abort();
        rt.shutdown();
    }
}

#[test]
fn targeted_abort_preserves_an_unpolled_peer() {
    for rt in pools() {
        let ex = LocalExecutor::new();
        for compact in [false, true] {
            let mut set = rt.join_set();
            let waiting = set.spawn(pending::<usize>()).unwrap();
            {
                let mut next = std::pin::pin!(set.join_next());
                assert!(next
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending());
            }
            let peer = set.spawn(async { 42 }).unwrap();
            let abort = if compact {
                set.compact_abort_handle(waiting).unwrap()
            } else {
                set.abort_handle(waiting).unwrap()
            };
            abort.abort();
            let (first, outcome) = ex.run_until(set.join_next()).unwrap();
            assert_eq!(set.len(), 1);
            assert!(set.abort_handle(first).is_none());
            abort.abort();
            let last = ex.run_until(set.join_next()).unwrap();
            if first == waiting {
                assert_eq!(outcome, Err(Cancelled.into()));
                assert_eq!(last, (peer, Ok(42)));
            } else {
                assert_eq!((first, outcome), (peer, Ok(42)));
                assert_eq!(last, (waiting, Err(Cancelled.into())));
            }
            assert!(set.abort_handle(waiting).is_none());
            assert!(set.compact_abort_handle(peer).is_none());
            assert!(ex.run_until(set.join_next()).is_none());
        }
        rt.shutdown();
    }
}

#[test]
fn escaped_waker_and_stale_abort_leave_successor_live() {
    for rt in pools() {
        let ex = LocalExecutor::new();
        let mut set = rt.join_set();
        let (signal, escaped) = ritsu::channel::oneshot::channel();
        let mut first_poll = Some(signal);
        let original = set
            .spawn(std::future::poll_fn(move |cx| {
                if let Some(send) = first_poll.take() {
                    send.send(cx.waker().clone()).unwrap();
                }
                std::task::Poll::<usize>::Pending
            }))
            .unwrap();
        let old_wake = ex.run_until(escaped).unwrap();
        let direct = set.abort_handle(original).unwrap();
        let compact = set.compact_abort_handle(original).unwrap();
        compact.abort();
        assert_eq!(
            ex.run_until(set.join_next()),
            Some((original, Err(Cancelled.into())))
        );

        let (send, receive) = ritsu::channel::oneshot::channel();
        let successor = set.spawn(async move { receive.await.unwrap() }).unwrap();
        assert_ne!(original, successor);
        assert!(set.abort_handle(original).is_none());
        direct.abort();
        old_wake.wake_by_ref();
        compact.abort();
        old_wake.wake();
        direct.abort();
        send.send(42).unwrap();
        assert_eq!(ex.run_until(set.join_next()), Some((successor, Ok(42))));
        assert!(set.is_empty());
        rt.shutdown();
    }
}

#[test]
fn repeated_bulk_abort_visits_sparse_and_reused_members_once() {
    for rt in pools() {
        let ex = LocalExecutor::new();
        let mut set = rt.join_set();
        let mut keys: Vec<_> = (0..8)
            .map(|_| set.spawn(pending::<usize>()).unwrap())
            .collect();
        let mut stale = Vec::new();
        for index in [6, 4, 2, 0] {
            let key = keys.remove(index);
            let handle = set.compact_abort_handle(key).unwrap();
            handle.abort();
            assert_eq!(
                ex.run_until(set.join_next()),
                Some((key, Err(Cancelled.into())))
            );
            stale.push((key, handle));
        }
        for _ in 0..2 {
            keys.push(set.spawn(pending::<usize>()).unwrap());
        }
        for (key, handle) in stale {
            handle.abort();
            assert!(set.abort_handle(key).is_none());
        }
        set.abort_all();
        set.abort_all();
        while let Some((key, outcome)) = ex.run_until(set.join_next()) {
            assert_eq!(outcome, Err(Cancelled.into()));
            let index = keys.iter().position(|k| *k == key).unwrap();
            keys.swap_remove(index);
            assert_eq!(set.len(), keys.len());
        }
        assert!(keys.is_empty());
        rt.shutdown();
    }
}

#[test]
fn dropping_set_reclaims_pending_and_unpolled_children_before_shutdown() {
    // Closing each sender makes the corresponding drop observable.
    for rt in pools() {
        let ex = LocalExecutor::new();
        let mut set = rt.join_set();
        let parent = Arc::new(Counter::default());
        let (first, first_gone) = ritsu::channel::oneshot::channel::<()>();
        let (second, second_gone) = ritsu::channel::oneshot::channel::<()>();
        set.spawn(async move {
            let held = first;
            pending::<()>().await;
            held
        })
        .unwrap();
        {
            let mut wait = std::pin::pin!(set.join_next());
            let waker = Waker::from(parent.clone());
            assert!(wait
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
        }
        set.spawn(std::future::ready(second)).unwrap();
        drop(set);
        assert!(ex.run_until(first_gone).is_err());
        assert!(ex.run_until(second_gone).is_err());
        assert_eq!(parent.0.load(Ordering::Relaxed), 0);
        assert_eq!(Arc::strong_count(&parent), 1);
        rt.shutdown();
    }
}

#[test]
fn finish_during_a_budget_split_scan_keeps_the_exact_generation() {
    for (scanned, selected) in [(0, 0), (4, 0), (4, 3), (4, 4), (4, 7), (8, 7)] {
        let rt = runtimes::new(1, 8).unwrap();
        let ex = LocalExecutor::new();
        let mut set = rt.join_set();
        let mut keys = Vec::new();
        let mut senders = Vec::new();
        for _ in 0..8 {
            let (send, receive) = ritsu::channel::oneshot::channel::<usize>();
            keys.push(set.spawn(async move { receive.await.unwrap() }).unwrap());
            senders.push(send);
        }

        let parent = Arc::new(Counter::default());
        ex.run_until(async {
            for _ in scanned..ritsu::coop::DEFAULT_BUDGET {
                ritsu::coop::checkpoint().await;
            }
            let mut wait = std::pin::pin!(set.join_next());
            let waker = Waker::from(parent.clone());
            assert!(wait
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
        });
        assert_eq!(parent.0.load(Ordering::Relaxed), 1);

        // Only the selected member can release capacity. Wait for the
        // same worker to process a later job before starting a new scan.
        senders.remove(selected).send(selected).unwrap();
        let barrier = ex.run_until(rt.spawn_wait(async {})).unwrap();
        ex.run_until(barrier).unwrap();
        let target = keys.remove(selected);
        assert_eq!(ex.run_until(set.join_next()), Some((target, Ok(selected))));
        assert!(set.abort_handle(target).is_none());
        assert_eq!(parent.0.load(Ordering::Relaxed), 1);

        // Refill the retired slot before settling an original peer. The
        // old generation must stay stale and peer observers must survive.
        let fresh: JoinKey = ex.run_until(set.spawn_wait(pending::<usize>())).unwrap();
        assert_ne!(fresh, target);
        assert!(set.abort_handle(target).is_none());
        keys.push(fresh);
        let sibling = if selected < 4 { 6 } else { 0 };
        senders.remove(sibling).send(42).unwrap();
        let peer = keys.remove(sibling);
        assert_eq!(ex.run_until(set.join_next()), Some((peer, Ok(42))));
        assert!(set.abort_handle(peer).is_none());
        assert!(set.abort_handle(fresh).is_some());

        set.abort_all();
        rt.shutdown();
        while let Some((key, outcome)) = ex.run_until(set.join_next()) {
            assert_eq!(outcome, Err(Cancelled.into()));
            let index = keys.iter().position(|k| *k == key).unwrap();
            keys.swap_remove(index);
        }
        assert!(keys.is_empty());
    }
}

#[test]
fn sparse_terminal_members_keep_their_payloads_across_bulk_abort() {
    let rt = runtimes::new(1, 8).unwrap();
    let ex = LocalExecutor::new();
    let mut set = rt.join_set();
    let mut members = Vec::new();
    let parent = Arc::new(Counter::default());
    for batch in [8, 2] {
        for _ in 0..batch {
            let (send, receive) = ritsu::channel::oneshot::channel::<Arc<usize>>();
            let (done, finished) = ritsu::channel::oneshot::channel();
            let task = async move {
                let value = receive.await.unwrap();
                done.send(()).unwrap();
                value
            };
            let key = ex.run_until(set.spawn_wait(task)).unwrap();
            members.push((key, send, finished));
        }
        // Every member is blocked on its own channel. Arm all observers
        // and abandon only the parent registration.
        {
            let mut wait = std::pin::pin!(set.join_next());
            let waker = Waker::from(parent.clone());
            assert!(wait
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
        }
        assert_eq!(Arc::strong_count(&parent), 1);
        if batch == 8 {
            // Leave holes and then refill only two of them.
            for index in [6, 4, 2, 0] {
                let (key, send, finished) = members.remove(index);
                send.send(Arc::new(index)).unwrap();
                ex.run_until(finished).unwrap();
                let joined = ex.run_until(set.join_next());
                assert_eq!(joined, Some((key, Ok(Arc::new(index)))));
            }
        }
    }

    let mut expected = Vec::new();
    for (i, (key, send, finished)) in members.into_iter().rev().enumerate() {
        let value = Arc::new(i);
        expected.push((key, Arc::downgrade(&value)));
        send.send(value).unwrap();
        ex.run_until(finished).unwrap();
    }
    // The sole worker can run this job only after returning the final
    // payload from its prior poll. No task is still waiting for input.
    let barrier = ex.run_until(rt.spawn_wait(async {})).unwrap();
    ex.run_until(barrier).unwrap();
    set.abort_all();
    set.abort_all();
    rt.shutdown();

    while let Some((key, result)) = ex.run_until(set.join_next()) {
        let index = expected.iter().position(|(k, _)| *k == key).unwrap();
        let (_, witness) = expected.swap_remove(index);
        let value = result.unwrap();
        assert!(Arc::ptr_eq(&value, &witness.upgrade().unwrap()));
        drop(value);
        assert!(witness.upgrade().is_none());
        assert!(set.abort_handle(key).is_none());
    }
    assert!(expected.is_empty());
    assert_eq!(parent.0.load(Ordering::Relaxed), 0);
}

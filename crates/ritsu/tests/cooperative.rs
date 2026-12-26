#[path = "support/backends.rs"]
mod backends;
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
    let rt = backends::ticket(2, 4).unwrap();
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

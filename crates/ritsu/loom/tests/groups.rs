use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::*;
#[allow(dead_code)]
#[path = "../../src/primitives/grant_steps.rs"]
mod grant_steps;
use grant_steps::*;
#[path = "../../src/primitives/subscription_steps.rs"]
mod subscription_steps;
use subscription_steps::poll_retry;
#[path = "../../src/sync/group_steps.rs"]
mod group_steps;
use group_steps::{add_work, arrives_last, finish_work, leave_group, work_ready};
macro_rules! run {
    ($($i:item)*)=>{ $(#[allow(dead_code)] $i)* };
}
include!("../../src/worker_error_steps.rs");
use loom::sync::atomic::{AtomicBool, Ordering};
worker_error_steps!(run);

#[test]
fn refill_and_repoll_preserve_completed_generation() {
    loom::model(|| {
        let mut q = BTreeMap::new();
        let mut next = 0;
        let mut ticket = Some(book(&mut q, &mut next, 1));
        let shared = Arc::new(Mutex::new((q, 1usize)));
        let other = shared.clone();
        let worker = thread::spawn(move || {
            let mut state = other.lock().unwrap();
            assert!(finish_work(&mut state.1));
            let batch = detach(&mut state.0);
            drop(state);
            assert!(add_work(&mut other.lock().unwrap().1));
            batch
        });
        let poll = {
            let mut state = shared.lock().unwrap();
            let ready = work_ready(state.1, ticket.is_some());
            poll_retry(&mut state.0, &mut next, &mut ticket, 2, ready)
        };
        let batch = worker.join().unwrap();
        assert_eq!(batch.get(&0), Some(if poll.0 { &1 } else { &2 }));
        let mut state = shared.lock().unwrap();
        if !poll.0 {
            let ready = work_ready(state.1, ticket.is_some());
            assert!(poll_retry(&mut state.0, &mut next, &mut ticket, 3, ready).0);
        }
        assert!(ticket.is_none());
        assert_eq!(state.1, 1);
        assert!(!work_ready(state.1, false));
    });
}

#[test]
fn cancellation_racing_last_arrival_removes_only_its_own_key() {
    loom::model(|| {
        let mut queue = BTreeMap::new();
        let mut next = 0;
        let early = book(&mut queue, &mut next, 1);
        let shared = Arc::new(Mutex::new(queue));
        let other = shared.clone();
        let peer = thread::spawn(move || {
            let mut q = other.lock().unwrap();
            let leader = arrives_last(q.len(), 2, false);
            if leader {
                assert_eq!(detach(&mut q).get(&early), Some(&1));
            }
            drop(q);
            let key = book(&mut other.lock().unwrap(), &mut next, 2);
            (leader, key)
        });
        let mut ticket = Some(early);
        let id = leave_group(&mut ticket).unwrap();
        let cancelled = withdraw(&mut shared.lock().unwrap(), id);
        let (leader, later) = peer.join().unwrap();
        assert_eq!(leader, cancelled.is_none());
        assert_eq!(cancelled, (!leader).then_some(1));
        assert!(leave_group(&mut ticket).is_none());
        assert!(later > early);
        let queue = shared.lock().unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.get(&later), Some(&2));
    });
}

#[test]
fn last_file_owner_publishes_prior_failure_before_zero() {
    loom::model(|| {
        let count = Arc::new(Mutex::new(2usize));
        let failed = Arc::new(AtomicBool::new(false));
        let c = count.clone();
        let f = failed.clone();
        let a = thread::spawn(move || {
            let last = depart(&f, true, || finish_work(&mut c.lock().unwrap()));
            if last {
                assert!(failed_worker(&f));
            }
            last
        });
        let last = depart(&failed, false, || finish_work(&mut count.lock().unwrap()));
        if last {
            assert!(failed_worker(&failed));
        }
        assert_ne!(a.join().unwrap(), last);
        assert_eq!(*count.lock().unwrap(), 0);
        assert!(failed_worker(&failed));
    });
}

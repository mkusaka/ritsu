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
#[allow(dead_code)]
#[path = "../../src/primitives/reset_steps.rs"]
mod reset_steps;
use reset_steps::{merge_signal, take_signal};
#[path = "../../src/permit_steps.rs"]
mod permit_steps;
use permit_steps::release_credit;
#[path = "../../src/primitives/credit_steps.rs"]
mod credit_steps;
use credit_steps::{cancel_credit, give, needs_budget, poll_credit};
macro_rules! run {
    ($($i:item)*) => { $(#[allow(dead_code)] $i)* };
}

#[derive(Default)]
struct State {
    q: BTreeMap<u128, usize>,
    free: usize,
    next: u128,
}
impl State {
    fn poll(&mut self, ticket: &mut Option<u128>, id: usize) -> bool {
        poll_credit(&mut self.q, &mut self.next, ticket, &mut self.free, id).0
    }
    fn release(&mut self, merge: bool) -> Option<(u128, usize)> {
        give(&mut self.q, &mut self.free, merge)
    }
    fn cancel(&mut self, ticket: &mut Option<u128>, merge: bool) -> Option<(u128, usize)> {
        cancel_credit(&mut self.q, ticket, &mut self.free, merge).1
    }
}

#[test]
fn two_releases_and_a_cancellation_conserve_two_independent_grants() {
    loom::model(|| {
        let mut pool = State::default();
        let mut first = None;
        let mut second = None;
        let mut third = None;
        assert!(!pool.poll(&mut first, 10));
        assert!(!pool.poll(&mut second, 20));
        assert!(!pool.poll(&mut third, 30));
        let state = Arc::new(Mutex::new(pool));
        let tasks = [state.clone(), state.clone()]
            .map(|remote| thread::spawn(move || remote.lock().unwrap().release(false)));
        let forwarded = state.lock().unwrap().cancel(&mut first, false);
        assert!(first.is_none());
        let mut deliveries = tasks
            .into_iter()
            .filter_map(|task| task.join().unwrap())
            .chain(forwarded)
            .collect::<Vec<_>>();
        deliveries.sort_unstable();
        assert!(deliveries == [(1, 20), (2, 30)] || deliveries == [(0, 10), (1, 20), (2, 30)]);
        let mut pool = state.lock().unwrap();
        assert!(pool.poll(&mut second, 21));
        assert!(pool.poll(&mut third, 31));
        assert!(second.is_none() && third.is_none() && pool.q.is_empty());
        assert_eq!(pool.free, 0);
        assert!(pool.cancel(&mut second, false).is_none());
        pool.release(false);
        pool.release(false);
        assert_eq!(pool.free, 2);
    });
}

// Keep the real detached dispatch and Rust destructors; replace the pool
// lock and the callback's request record with Loom synchronization.
#[path = "../../src/sync/grant_request.rs"]
mod grant_request;
use std::{
    sync::Arc as Target,
    task::{Wake, Waker},
};

fn wake_selected(w: Waker) {
    w.wake();
}

type Line = Arc<Mutex<(BTreeMap<u128, Waker>, usize)>>;
struct Pending(Line, Option<u128>);
impl Drop for Pending {
    fn drop(&mut self) {
        let (old, next) = {
            let mut state = self.0.lock().unwrap();
            let (queue, free) = &mut *state;
            cancel_credit(queue, &mut self.1, free, false)
        };
        grant_request::request_grant(next);
        drop(old);
    }
}

struct Observer(usize, Arc<Mutex<Vec<usize>>>);
impl Wake for Observer {
    fn wake(self: Target<Self>) {
        self.1.lock().unwrap().push(self.0);
        if self.0 == 0 {
            panic!("head wake");
        }
    }
}

fn enroll<const N: usize>(
    queue: &mut BTreeMap<u128, Waker>,
    next: &mut u128,
    ids: [usize; N],
    calls: &Arc<Mutex<Vec<usize>>>,
) -> [Option<u128>; N] {
    ids.map(|id| {
        let mut ticket = None;
        let w = Waker::from(Target::new(Observer(id, calls.clone())));
        assert!(!poll_credit(queue, next, &mut ticket, &mut 0, w).0);
        ticket
    })
}

fn detach_grant(line: &Line) -> Option<(u128, Waker)> {
    let mut state = line.lock().unwrap();
    let (queue, free) = &mut *state;
    give(queue, free, false)
}

#[test]
fn dropping_head_races_a_panicking_detached_request() {
    loom::model(|| {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut queue = BTreeMap::new();
        let tickets = enroll(&mut queue, &mut 0, [0, 1], &calls);
        let line = Arc::new(Mutex::new((queue, 0)));
        let first = Pending(line.clone(), tickets[0]);
        let second = Pending(line.clone(), tickets[1]);
        let remote = line.clone();
        let release = thread::spawn(move || {
            let wake = detach_grant(&remote);
            let selected_head = wake.as_ref().unwrap().0 == 0;
            let result = std::panic::catch_unwind(|| grant_request::request_grant(wake));
            assert_eq!(result.is_err(), selected_head);
            selected_head
        });
        drop(first);
        let head = release.join().unwrap();
        drop(second);
        let mut seen = calls.lock().unwrap();
        seen.sort_unstable();
        assert_eq!(*seen, if head { vec![0, 1] } else { vec![1] });
        let state = line.lock().unwrap();
        assert!(state.0.is_empty());
        assert_eq!(state.1, 1);
    });
}

#[test]
fn observer_drop_unwinds_a_staged_grant_while_the_next_waiter_cancels() {
    struct Delivery(Option<Line>);
    impl Drop for Delivery {
        fn drop(&mut self) {
            if let Some(line) = &self.0 {
                grant_request::request_grant(detach_grant(line));
            }
        }
    }
    struct Fail;
    impl Wake for Fail {
        fn wake(self: Target<Self>) {
            drop(self);
        }
    }
    impl Drop for Fail {
        fn drop(&mut self) {
            panic!("unused observer");
        }
    }
    loom::model(|| {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut queue = BTreeMap::new();
        let (mut next, mut free) = (0, 0);
        let [mut head, peer, last] = enroll(&mut queue, &mut next, [1, 2, 3], &calls);
        grant_request::request_grant(give(&mut queue, &mut free, false));
        let (ready, unused) = poll_credit(
            &mut queue,
            &mut next,
            &mut head,
            &mut free,
            Target::new(Fail).into(),
        );
        assert!(ready && head.is_none());
        let line = Arc::new(Mutex::new((queue, free)));
        let peer = Pending(line.clone(), peer);
        let last = Pending(line.clone(), last);
        let cancel = thread::spawn(move || drop(peer));
        let mut source = Some(line.clone());
        let delivery = Delivery(stage_lease(&mut source, ready));
        let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _armed = delivery;
            drop(unused);
        }))
        .unwrap_err();
        assert_eq!(error.downcast_ref::<&str>(), Some(&"unused observer"));
        cancel.join().unwrap();
        drop(last);
        let mut seen = calls.lock().unwrap();
        seen.sort_unstable();
        assert!(*seen == [1, 3] || *seen == [1, 2, 3]);
        let state = line.lock().unwrap();
        assert!(state.0.is_empty());
        assert_eq!(state.1, 1);
    });
}

#[test]
fn selected_signal_cancellation_merges_with_concurrent_set() {
    loom::model(|| {
        let mut pool = State::default();
        let mut first = None;
        assert!(!pool.poll(&mut first, 7));
        assert_eq!(pool.release(true), Some((0, 7)));
        let state = Arc::new(Mutex::new(pool));
        let remote = state.clone();
        let producer = thread::spawn(move || remote.lock().unwrap().release(true));
        assert!(state.lock().unwrap().cancel(&mut first, true).is_none());
        assert!(producer.join().unwrap().is_none());
        let mut pool = state.lock().unwrap();
        assert_eq!(pool.free, 1);
        let mut other = None;
        assert!(pool.poll(&mut other, 8));
        assert_eq!(pool.free, 0);
    });
}

include!("../../src/io/buffer_pool_steps.rs");
pool_steps!(run);
clear_steps!(run);

#[test]
fn published_credit_always_has_a_clean_buffer_after_cancellation() {
    loom::model(|| {
        let mut state = State::default();
        let mut ticket = None;
        assert!(!state.poll(&mut ticket, 0));
        let rights = Arc::new(Mutex::new(state));
        let storage = Arc::new(Mutex::new(Vec::new()));
        let entries = storage.clone();
        let available = rights.clone();
        let producer = thread::spawn(move || {
            let mut bytes = vec![42u8; 4];
            clear_bytes(&mut bytes);
            recycle(&mut entries.lock().unwrap(), bytes);
            available.lock().unwrap().release(false);
        });
        let mut second = None;
        let ready = {
            let mut state = rights.lock().unwrap();
            state.cancel(&mut ticket, false);
            state.poll(&mut second, 1)
        };
        if !ready {
            producer.join().unwrap();
            assert!(rights.lock().unwrap().poll(&mut second, 1));
        } else {
            assert_eq!(checkout(&mut storage.lock().unwrap()), Some(vec![0; 4]));
            producer.join().unwrap();
            return;
        }
        assert_eq!(checkout(&mut storage.lock().unwrap()), Some(vec![0; 4]));
    });
}

#[test]
fn combined_inventory_forwards_or_releases_exactly_once() {
    loom::model(|| {
        let mut state = State {
            next: u128::MAX - 3,
            ..State::default()
        };
        let mut first = None;
        let mut second = None;
        assert!(!state.poll(&mut first, 1));
        assert!(!state.poll(&mut second, 2));
        let mut third = None;
        assert!(!state.poll(&mut third, 3));
        assert_eq!(state.next, u128::MAX);
        let inventory = Arc::new(Mutex::new((state, Vec::new())));
        let producer = inventory.clone();
        let release = thread::spawn(move || {
            let mut bytes = vec![1; 3];
            clear_bytes(&mut bytes);
            let mut locked = producer.lock().unwrap();
            recycle(&mut locked.1, bytes);
            locked.0.release(false)
        });
        let forwarded = inventory.lock().unwrap().0.cancel(&mut first, false);
        let sent = release.join().unwrap();
        let mut locked = inventory.lock().unwrap();
        assert_eq!(forwarded.or(sent), Some((u128::MAX - 2, 2)));
        assert_eq!(locked.0.free, 0);
        assert!(locked.0.poll(&mut second, 2));
        assert_eq!(checkout(&mut locked.1), Some(vec![0; 3]));
        assert_eq!(locked.0.q, BTreeMap::from([(u128::MAX - 1, 3)]));
        assert_eq!(locked.0.cancel(&mut third, false), None);
        assert!(locked.0.q.is_empty() && locked.1.is_empty());
    })
}

#[path = "../../src/primitives/lease_steps.rs"]
mod lease_steps;
use lease_steps::{commit_lease, stage_lease};

#[test]
fn staged_rollback_and_cancellation_forward_to_the_last_live_ticket() {
    loom::model(|| {
        let mut pool = State::default();
        let mut first = None;
        let mut second = None;
        let mut third = None;
        assert!(!pool.poll(&mut first, 1));
        assert!(!pool.poll(&mut second, 2));
        assert!(!pool.poll(&mut third, 3));
        assert_eq!(pool.release(false), Some((0, 1)));
        let mut source = Some(1);
        let mut delivery = stage_lease(&mut source, pool.poll(&mut first, 11));
        assert!(source.is_none() && first.is_none());
        let shared = Arc::new(Mutex::new(pool));
        let other = shared.clone();
        let cancel = thread::spawn(move || other.lock().unwrap().cancel(&mut second, false));
        let rollback = shared.lock().unwrap().release(false);
        assert_eq!(delivery.take(), Some(1));
        let forwarding = cancel.join().unwrap();
        assert!(matches!(
            (rollback, forwarding),
            (Some((1, 2)), Some((2, 3))) | (Some((2, 3)), None)
        ));
        let mut state = shared.lock().unwrap();
        let mut source = Some(3);
        let mut delivery = stage_lease(&mut source, state.poll(&mut third, 33));
        assert_eq!(commit_lease(&mut delivery), 3);
        assert!(delivery.is_none() && source.is_none());
        assert!(state.q.is_empty() && third.is_none());
        assert!(state.release(false).is_none());
        assert_eq!(state.free, 1);
    });
}

#[test]
fn final_ticket_can_refresh_receive_and_return_a_permit() {
    loom::model(|| {
        let mut pool = State {
            next: u128::MAX - 1,
            ..State::default()
        };
        let mut ticket = None;
        assert!(!pool.poll(&mut ticket, 10));
        assert_eq!(pool.next, u128::MAX);
        let state = Arc::new(Mutex::new(pool));
        let remote = state.clone();
        let release = thread::spawn(move || remote.lock().unwrap().release(false));
        let received = state.lock().unwrap().poll(&mut ticket, 20);
        assert_eq!(
            release.join().unwrap(),
            Some((u128::MAX - 1, if received { 10 } else { 20 }))
        );
        let mut pool = state.lock().unwrap();
        if !received {
            assert!(pool.poll(&mut ticket, 30));
        }
        assert!(ticket.is_none());
        assert!(pool.release(false).is_none());
        assert!(pool.poll(&mut ticket, 40));
        assert!(ticket.is_none() && pool.q.is_empty());
        assert_eq!(pool.next, u128::MAX);
    });
}

#[test]
fn notify_rollback_races_publication_after_selection() {
    for with_peer in [false, true] {
        loom::model(move || {
            let mut pool = State::default();
            let mut first = None;
            let mut second = None;
            assert!(!pool.poll(&mut first, 1));
            if with_peer {
                assert!(!pool.poll(&mut second, 2));
            }
            assert_eq!(pool.release(true), Some((0, 1)));
            let mut source = Some(1);
            let mut delivery = stage_lease(&mut source, pool.poll(&mut first, 11));
            assert!(first.is_none() && source.is_none());
            let state = Arc::new(Mutex::new(pool));
            let remote = state.clone();
            let publish = thread::spawn(move || remote.lock().unwrap().release(true));
            assert_eq!(delivery.take(), Some(1));
            let rollback = state.lock().unwrap().release(true);
            let wakes = [rollback, publish.join().unwrap()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            let mut pool = state.lock().unwrap();
            if with_peer {
                assert_eq!(wakes, [(1, 2)]);
                assert!(pool.poll(&mut second, 22));
            } else {
                assert!(wakes.is_empty());
            }
            // With a peer, one signal was reserved and one buffered.
            // Without one, two publications coalesced into one.
            assert_eq!(pool.free, 1);
            assert!(pool.poll(&mut None, 3));
            assert_eq!(pool.free, 0);
        });
    }
}

#[test]
fn publication_and_rollback_preserve_the_queued_suffix() {
    loom::model(|| {
        let mut pool = State::default();
        let mut tickets = [None; 4];
        for (i, ticket) in tickets.iter_mut().enumerate() {
            assert!(!pool.poll(ticket, i + 10));
        }
        assert_eq!(pool.release(true), Some((0, 10)));
        let mut source = Some(42);
        let staged = stage_lease(&mut source, pool.poll(&mut tickets[0], 20));
        assert!(tickets[0].is_none() && source.is_none());
        let state = Arc::new(Mutex::new(pool));
        let remote = state.clone();
        let publish = thread::spawn(move || remote.lock().unwrap().release(true).unwrap());
        assert_eq!(staged, Some(42));
        let rollback = state.lock().unwrap().release(true).unwrap();
        let mut notices = [rollback, publish.join().unwrap()];
        notices.sort_unstable();
        assert_eq!(notices, [(1, 11), (2, 12)]);
        let mut pool = state.lock().unwrap();
        assert_eq!(pool.free, 0);
        assert_eq!(pool.q, BTreeMap::from([(3, 13)]));
        // The second recipient can run before the first one cancels.
        assert!(pool.poll(&mut tickets[2], 22));
        assert_eq!(pool.cancel(&mut tickets[1], true), Some((3, 13)));
        assert!(pool.poll(&mut tickets[3], 23));
        assert!(pool.q.is_empty() && pool.free == 0);
    })
}

#[test]
fn exhausted_repoll_racing_release_refreshes_or_accepts_a_selected_credit() {
    loom::model(|| {
        let mut pool = State::default();
        let mut first = None;
        let mut second = None;
        assert!(!pool.poll(&mut first, 10));
        assert!(!pool.poll(&mut second, 20));
        let state = Arc::new(Mutex::new(pool));
        let remote = state.clone();
        let release = thread::spawn(move || remote.lock().unwrap().release(false));
        let id = first.unwrap();
        let ready = {
            let mut pool = state.lock().unwrap();
            assert!(!needs_budget(first, pool.free));
            pool.poll(&mut first, 11)
        };
        let wake = release.join().unwrap();
        assert_eq!(wake, Some((id, if ready { 10 } else { 11 })));
        let mut pool = state.lock().unwrap();
        let forwarded = if ready {
            pool.release(false)
        } else {
            pool.cancel(&mut first, false)
        };
        assert_eq!(forwarded, Some((second.unwrap(), 20)));
        assert!(pool.poll(&mut second, 21));
        assert_eq!(pool.free, 0);
        assert!(pool.release(false).is_none());
        assert_eq!(pool.free, 1);
    });
}

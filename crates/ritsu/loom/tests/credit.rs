use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
#[path = "../../../verus-async/src/waiter.rs"]
mod waiter;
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
use lease_steps::{commit_lease, free_turn, stage_lease};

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
fn direct_reader_cannot_cross_a_reserved_or_active_writer() {
    loom::model(|| {
        let mut state = State::default();
        let mut writer_ticket = None;
        assert!(!state.poll(&mut writer_ticket, 1));
        let shared = Arc::new((Mutex::new(state), Mutex::new(Some(42usize))));
        let peer = shared.clone();
        let writer = thread::spawn(move || {
            let mut gate = peer.0.lock().unwrap();
            assert_eq!(gate.release(false), Some((0, 1)));
            drop(gate);
            assert!(peer.0.lock().unwrap().poll(&mut writer_ticket, 2));
            let value = peer.1.lock().unwrap().take().unwrap();
            thread::yield_now();
            *peer.1.lock().unwrap() = Some(value + 1);
            assert!(peer.0.lock().unwrap().release(false).is_none());
        });
        let gate = shared.0.lock().unwrap();
        if free_turn(gate.free) {
            assert_eq!(*shared.1.lock().unwrap(), Some(43));
        }
        drop(gate);
        writer.join().unwrap();
        assert!(free_turn(shared.0.lock().unwrap().free));
        assert_eq!(*shared.1.lock().unwrap(), Some(43));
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

#[allow(dead_code)]
#[path = "../../src/sync/drain_steps.rs"]
mod drain_steps;
#[path = "../../src/sync/lock_steps.rs"]
mod lock_steps;
mod conditional {
    use super::drain_steps::{finish_reader, reserve};
    use super::lock_steps::restore;
    use super::{free_turn, take_signal, thread, Arc, Mutex, State};
    include!("../../src/primitives/turn_steps.rs");

    #[test]
    fn conditional_writer_charges_only_after_the_final_reader_reports() {
        loom::model(|| {
            let value = Arc::new(42);
            let reader = value.clone();
            let gate = Mutex::new(State {
                free: 1,
                ..State::default()
            });
            let data = Arc::new(Mutex::new((Some(value), 2usize)));
            let peer = data.clone();
            let report = thread::spawn(move || {
                drop(reader);
                assert!(finish_reader(&mut peer.lock().unwrap().1, &mut None::<()>).is_none());
            });
            let probe = || {
                let mut gate = gate.lock().unwrap();
                claim_turn!(
                    free_turn(gate.free),
                    {
                        let mut state = data.lock().unwrap();
                        let (slot, refs) = &mut *state;
                        reserve(slot, *refs)
                    },
                    take_signal(&mut gate.free)
                )
            };
            let result = probe();
            report.join().unwrap();
            assert_eq!(free_turn(gate.lock().unwrap().free), result.is_none());
            let mut value = result.or_else(probe).unwrap();
            *Arc::get_mut(&mut value).unwrap() += 1;
            assert_eq!(*value, 43);
            assert!(probe().is_none());
            restore(&mut data.lock().unwrap().0, value);
            assert!(gate.lock().unwrap().release(false).is_none());
            assert!(free_turn(gate.lock().unwrap().free));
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

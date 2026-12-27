//! Run actual FIFO and B-tree transitions under one Loom mutex.
//! Compare late cancellation against a competing unregistered caller.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::{BTreeMap, VecDeque};
#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::*;
#[path = "../../src/channel_steps.rs"]
mod channel_steps;
use channel_steps::{admit_input, commit, consume, permit_read, seal, TryRecvError, TrySendError};
#[path = "../../src/writer_steps.rs"]
mod writer_steps;
use writer_steps::{pass_writer, start_writer};
#[path = "../../src/retry_steps.rs"]
mod retry_steps;
use retry_steps::{retry_ready, transfer_retry};
include!("../../src/channel/drop_retry.rs");

struct State {
    values: VecDeque<usize>,
    pending: BTreeMap<u128, usize>,
    owed: Vec<usize>,
}
impl State {
    fn select(&mut self) {
        if let Some((_, id)) = extract(&mut self.pending) {
            assert!(!self.owed.contains(&id));
            self.owed.push(id);
        }
    }
    fn cancel(&mut self, writer: bool) {
        let mut ticket = Some(0);
        let (removed, wake) = cancel_retry!(
            abandon(&mut self.pending, &mut ticket),
            retry_ready(writer, false, self.values.len(), 2),
            extract(&mut self.pending)
        );
        assert!(ticket.is_none());
        if removed.is_none() {
            let i = self.owed.iter().position(|&v| v == 0).unwrap();
            self.owed.swap_remove(i);
        }
        if let Some((_, id)) = wake {
            assert!(removed.is_none() && !self.owed.contains(&id));
            self.owed.push(id);
        }
    }
}

fn race(writer: bool) {
    loom::model(move || {
        let mut pending = BTreeMap::new();
        let mut next = 0;
        for id in 0..3 {
            book(&mut pending, &mut next, id);
        }
        let state = Arc::new(Mutex::new(State {
            values: if writer {
                VecDeque::from([0, 1])
            } else {
                VecDeque::new()
            },
            pending,
            owed: Vec::new(),
        }));
        let owner = state.clone();
        let cancelling = thread::spawn(move || owner.lock().unwrap().cancel(writer));
        let other = state.clone();
        let newcomer = thread::spawn(move || {
            let mut s = other.lock().unwrap();
            if writer {
                if commit(&mut s.values, false, 2, 9).is_ok() {
                    assert!(!pass_writer(false, s.values.len(), 2));
                }
            } else {
                let _ = consume(&mut s.values, false);
            }
        });
        for n in 0..2 {
            let mut s = state.lock().unwrap();
            if writer {
                let before = s.values.len();
                consume(&mut s.values, false).unwrap();
                if start_writer(before, 2) {
                    s.select();
                }
            } else {
                commit(&mut s.values, false, 2, n).unwrap();
                s.select();
            }
        }
        cancelling.join().unwrap();
        newcomer.join().unwrap();
        let s = state.lock().unwrap();
        assert!(!s.owed.contains(&0));
        assert!(!s.pending.contains_key(&0));
        assert_eq!(s.pending.len() + s.owed.len(), 2);
        if writer {
            assert!(s.values.len() < 2);
            assert!(!s.owed.is_empty());
        } else {
            assert!(s.owed.len() >= s.values.len());
        }
    });
}
#[test]
fn cancelled_writer_and_barging_send() {
    race(true);
}
#[test]
fn cancelled_reader_and_barging_receive() {
    race(false);
}

#[allow(dead_code)]
#[path = "../../src/primitives/grant_steps.rs"]
mod grant_steps;
use grant_steps::*;
#[path = "../../src/primitives/subscription_steps.rs"]
mod subscription_steps;
use subscription_steps::poll_retry;

#[test]
fn selected_retry_racing_refill_and_cancellation() {
    loom::model(|| {
        let mut map = BTreeMap::new();
        let mut next = 0;
        let mut ticket = None;
        assert_eq!(
            poll_retry(&mut map, &mut next, &mut ticket, 10, false),
            (false, None)
        );
        let peer = book(&mut map, &mut next, 20);
        assert_eq!(extract(&mut map), Some((0, 10)));
        let state = Arc::new(Mutex::new((map, true)));
        let other = state.clone();
        let refill = thread::spawn(move || {
            other.lock().unwrap().1 = false;
        });
        let outcome = {
            let mut guard = state.lock().unwrap();
            let ready = guard.1;
            poll_retry(&mut guard.0, &mut next, &mut ticket, 11, ready)
        };
        if outcome.0 {
            assert_eq!(outcome.1, Some(11));
            assert!(ticket.is_none());
        } else {
            assert_eq!(ticket, Some(2));
            let mut guard = state.lock().unwrap();
            let first = extract(&mut guard.0);
            assert_eq!(first, Some((peer, 20)));
            let result = abandon(&mut guard.0, &mut ticket);
            assert_eq!(result, (Some(11), false));
            assert!(guard.0.is_empty());
        }
        refill.join().unwrap();
        let mut guard = state.lock().unwrap();
        assert_eq!(abandon(&mut guard.0, &mut ticket), (None, false));
        if outcome.0 {
            assert_eq!(extract(&mut guard.0), Some((peer, 20)));
        }
        assert!(guard.0.is_empty());
    });
}

include!("../../src/retry_cut.rs");

#[test]
fn selected_sender_commits_or_requeues_before_a_newcomer_can_intervene() {
    loom::model(|| {
        let mut pending = BTreeMap::new();
        let mut next = 0;
        let mut ticket = Some(book(&mut pending, &mut next, 1));
        assert_eq!(extract(&mut pending), Some((0, 1)));
        let shared = Arc::new(Mutex::new((VecDeque::new(), pending, false)));
        let peer = shared.clone();
        let newcomer = thread::spawn(move || {
            let mut state = peer.lock().unwrap();
            let closed = state.2;
            commit(&mut state.0, closed, 1, 8)
        });
        let peer = shared.clone();
        let close = thread::spawn(move || {
            let mut state = peer.lock().unwrap();
            assert!(seal(&mut state.2));
            detach(&mut state.1)
        });
        let mut value = Some(7);
        let result = {
            let mut state = shared.lock().unwrap();
            let (fifo, queue, closed) = &mut *state;
            let ready = retry_ready(true, *closed, fifo.len(), 1);
            retry_cut!(
                poll_retry(queue, &mut next, &mut ticket, 2, ready),
                commit(fifo, *closed, 1, value.take().unwrap())
            )
        };
        let other = newcomer.join().unwrap();
        let batch = close.join().unwrap();
        let state = shared.lock().unwrap();
        assert!(state.2);
        match result.0 {
            Some(Ok(())) => {
                assert!(other.is_err());
                assert_eq!(state.0.front(), Some(&7));
            }
            Some(Err(TrySendError::Closed(7))) => assert!(value.is_none()),
            None => {
                assert_eq!(value, Some(7));
                assert!(other.is_ok());
                assert_eq!(batch.get(&ticket.unwrap()), Some(&2));
            }
            _ => panic!("capacity changed during a locked recheck"),
        }
        assert_eq!(state.0.front() == Some(&8), other.is_ok());
        assert_eq!(result.0.is_some(), ticket.is_none());
    });
}

#[test]
fn selected_receiver_cannot_double_consume_a_stolen_payload() {
    loom::model(|| {
        let mut pending = BTreeMap::new();
        let mut next = 0;
        let mut ticket = Some(book(&mut pending, &mut next, 1));
        assert_eq!(extract(&mut pending), Some((0, 1)));
        let shared = Arc::new(Mutex::new((VecDeque::from([5]), pending)));
        let peer = shared.clone();
        let newcomer = thread::spawn(move || consume(&mut peer.lock().unwrap().0, false));
        let result = {
            let mut state = shared.lock().unwrap();
            let (fifo, queue) = &mut *state;
            let ready = retry_ready(false, false, fifo.len(), 1);
            retry_cut!(
                poll_retry(queue, &mut next, &mut ticket, 2, ready),
                consume(fifo, false)
            )
        };
        let other = newcomer.join().unwrap();
        let mut state = shared.lock().unwrap();
        assert_eq!(result.0.is_some(), ticket.is_none());
        if other.is_ok() {
            assert_eq!(other, Ok(5));
            assert_eq!(result.0, None);
            assert_eq!(extract(&mut state.1), Some((1, 2)));
        } else {
            assert_eq!(result.0, Some(Ok(5)));
            assert!(state.1.is_empty());
        }
        assert!(state.0.is_empty());
    });
}

#[path = "../../src/retire_fifo.rs"]
mod retire_fifo;
use retire_fifo::close_fifo;

#[test]
fn close_and_last_receiver_drop_collect_an_accepted_payload_once() {
    loom::model(|| {
        let queue = Arc::new(Mutex::new((VecDeque::new(), false)));
        let writer = queue.clone();
        let send = thread::spawn(move || {
            let mut state = writer.lock().unwrap();
            let (fifo, closed) = &mut *state;
            commit(fifo, *closed, 1, 11)
        });
        let peer = queue.clone();
        let graceful = thread::spawn(move || {
            let mut state = peer.lock().unwrap();
            let (fifo, closed) = &mut *state;
            close_fifo(fifo, closed, false)
        });
        let (sealed, retired) = {
            let mut state = queue.lock().unwrap();
            let (fifo, closed) = &mut *state;
            close_fifo(fifo, closed, true)
        };
        let (first, empty) = graceful.join().unwrap();
        assert_ne!(first, sealed);
        assert!(empty.is_none());
        let retired = retired.unwrap();
        match send.join().unwrap() {
            Ok(()) => assert_eq!(retired, VecDeque::from([11])),
            Err(TrySendError::Closed(11)) => assert!(retired.is_empty()),
            _ => unreachable!(),
        }
        assert!(queue.lock().unwrap().0.is_empty());
    });
}

#[test]
fn final_endpoint_destructors_race_with_a_surviving_sender() {
    #[derive(Default)]
    struct Inbox {
        fifo: VecDeque<usize>,
        closed: bool,
        closes: [usize; 2],
        retired: Option<VecDeque<usize>>,
    }
    struct Side<const READER: bool>(Arc<Mutex<Inbox>>);
    impl<const READER: bool> Drop for Side<READER> {
        fn drop(&mut self) {
            let mut state = self.0.lock().unwrap();
            let Inbox {
                fifo,
                closed,
                closes,
                retired,
            } = &mut *state;
            closes[usize::from(READER)] += 1;
            let (_, suffix) = close_fifo(fifo, closed, READER);
            if let Some(suffix) = suffix {
                assert!(retired.replace(suffix).is_none());
            }
        }
    }
    loom::model(|| {
        let queue = Arc::new(Mutex::new(Inbox::default()));
        let tx = Arc::new(Side::<false>(queue.clone()));
        let rx = Side::<true>(queue.clone());
        let peer = tx.clone();
        let sender = thread::spawn(move || {
            let mut state = peer.0.lock().unwrap();
            assert_eq!(state.closes[0], 0);
            let closed = state.closed;
            commit(&mut state.fifo, closed, 1, 42)
        });
        let receiver = thread::spawn(move || drop(rx));
        drop(tx);
        let sent = sender.join().unwrap();
        receiver.join().unwrap();
        let mut state = queue.lock().unwrap();
        assert!(state.closed && state.fifo.is_empty());
        assert_eq!(state.closes, [1, 1]);
        let retired = state.retired.take().unwrap();
        match sent {
            Ok(()) => assert_eq!(retired, VecDeque::from([42])),
            Err(TrySendError::Closed(42)) => assert!(retired.is_empty()),
            _ => unreachable!(),
        }
    });
}

include!("../../src/close_channel.rs");

#[test]
fn first_close_alone_claims_both_maps_and_final_drop_always_retires() {
    loom::model(|| {
        let shared = Arc::new(Mutex::new((
            VecDeque::from([3]),
            false,
            BTreeMap::from([(0u128, 10usize)]),
            BTreeMap::from([(0u128, 20usize)]),
        )));
        let close = |guard: &mut (
            VecDeque<usize>,
            bool,
            BTreeMap<u128, usize>,
            BTreeMap<u128, usize>,
        ),
                     discard| {
            let (fifo, closed, readers, writers) = guard;
            close_channel!(
                close_fifo(fifo, closed, discard),
                detach(readers),
                detach(writers)
            )
        };
        let other = shared.clone();
        let graceful = thread::spawn(move || close(&mut other.lock().unwrap(), false));
        let (last, suffix) = close(&mut shared.lock().unwrap(), true);
        let (first, none) = graceful.join().unwrap();
        assert!(none.is_none());
        assert_eq!(suffix, Some(VecDeque::from([3])));
        assert_ne!(first.is_some(), last.is_some());
        let (readers, writers) = first.or(last).unwrap();
        assert_eq!(readers, BTreeMap::from([(0, 10)]));
        assert_eq!(writers, BTreeMap::from([(0, 20)]));
        let state = shared.lock().unwrap();
        assert!(state.0.is_empty() && state.1 && state.2.is_empty() && state.3.is_empty());
    });
}

#[path = "../../src/sleeper_steps.rs"]
mod sleeper_steps;
use sleeper_steps::{enroll, resume, signal};

#[test]
fn sleeping_receivers_finish_after_delayed_signal_and_close() {
    use loom::sync::Condvar;
    loom::model(|| {
        let pair = Arc::new((Mutex::new((VecDeque::new(), false, 0usize)), Condvar::new()));
        let receiver = || {
            let reader = pair.clone();
            thread::spawn(move || {
                let mut state = reader.0.lock().unwrap();
                loop {
                    let (fifo, closed, sleepers) = &mut *state;
                    if !enroll(sleepers, fifo.len(), *closed) {
                        return consume(fifo, *closed);
                    }
                    state = reader.1.wait(state).unwrap();
                    resume(&mut state.2);
                }
            })
        };
        let a = receiver();
        let b = receiver();
        let notify = {
            let mut state = pair.0.lock().unwrap();
            commit(&mut state.0, false, 1, 17).unwrap();
            signal(state.2)
        };
        if notify {
            pair.1.notify_one();
        }
        {
            let mut state = pair.0.lock().unwrap();
            assert!(seal(&mut state.1));
        }
        pair.1.notify_all();
        let values = [a.join().unwrap(), b.join().unwrap()];
        assert!(values.contains(&Ok(17)));
        assert!(values.contains(&Err(TryRecvError::Closed)));
        let state = pair.0.lock().unwrap();
        assert_eq!(state.2, 0);
        assert!(state.0.is_empty());
    });
}

#[allow(dead_code)]
#[path = "../../src/channel/retry_role.rs"]
mod retry_role;
use retry_role::{new_role, route, RetryRole};

#[test]
fn identical_ticket_numbers_cannot_cross_retry_directions() {
    loom::model(|| {
        let mut sender = new_role::<true>();
        let mut receiver = new_role::<false>();
        let mut readers = BTreeMap::new();
        let mut writers = BTreeMap::new();
        let mut rn = 0;
        let mut wn = 0;
        receiver.ticket = Some(book(
            route::<_, false>(&mut readers, &mut writers),
            &mut rn,
            10,
        ));
        sender.ticket = Some(book(
            route::<_, true>(&mut readers, &mut writers),
            &mut wn,
            20,
        ));
        assert_eq!(sender.ticket, receiver.ticket);
        let queues = Arc::new(Mutex::new((readers, writers)));
        let other = queues.clone();
        let cancelled = thread::spawn(move || {
            let mut state = other.lock().unwrap();
            let (r, w) = &mut *state;
            withdraw(route::<_, true>(r, w), sender.ticket.take().unwrap())
        });
        {
            let mut state = queues.lock().unwrap();
            let (r, w) = &mut *state;
            let q = route::<_, false>(r, w);
            assert_eq!(refresh(q, receiver.ticket.unwrap(), 11), Ok(10));
            assert_eq!(extract(q), Some((0, 11)));
        }
        assert_eq!(cancelled.join().unwrap(), Some(20));
        let state = queues.lock().unwrap();
        assert!(state.0.is_empty() && state.1.is_empty());
    });
}

#[allow(dead_code)]
#[path = "../../src/channel/suspension.rs"]
mod suspension;
use suspension::{consume_pending, suspend};

#[test]
fn concrete_future_owns_one_payload_after_selected_retry_races_a_newcomer() {
    loom::model(|| {
        let mut pending = suspend::<_, true>(7);
        let mut readers = BTreeMap::new();
        let mut writers = BTreeMap::new();
        let mut next = 0;
        let result = retry_cut!(
            poll_retry(
                route::<_, true>(&mut readers, &mut writers),
                &mut next,
                &mut pending.role.ticket,
                1,
                false
            ),
            consume_pending(&mut pending)
        );
        assert_eq!(result, (None, None));
        assert_eq!(extract(&mut writers), Some((0, 1)));
        let values = Arc::new(Mutex::new(VecDeque::new()));
        let other = values.clone();
        let newcomer = thread::spawn(move || commit(&mut other.lock().unwrap(), false, 1, 8));
        let result = {
            let mut fifo = values.lock().unwrap();
            let ready = retry_ready(true, false, fifo.len(), 1);
            retry_cut!(
                poll_retry(
                    route::<_, true>(&mut readers, &mut writers),
                    &mut next,
                    &mut pending.role.ticket,
                    2,
                    ready
                ),
                commit(&mut fifo, false, 1, consume_pending(&mut pending))
            )
        };
        let competing = newcomer.join().unwrap();
        let mut fifo = values.lock().unwrap();
        match result {
            (Some(Ok(())), Some(2)) => {
                assert_eq!(competing, Err(TrySendError::Full(8)));
                assert!(pending.role.ticket.is_none() && pending.payload.is_none());
                assert_eq!(consume(&mut fifo, false), Ok(7));
            }
            (None, None) => {
                assert_eq!(competing, Ok(()));
                assert_eq!(pending.role.ticket, Some(1));
                assert_eq!(pending.payload, Some(7));
                let cancelled = cancel_retry!(
                    abandon(&mut writers, &mut pending.role.ticket),
                    retry_ready(true, false, fifo.len(), 1),
                    extract(&mut writers)
                );
                assert_eq!(cancelled, (Some(2), None));
                assert_eq!(consume(&mut fifo, false), Ok(8));
            }
            _ => panic!("selected sender lost its payload"),
        }
        assert!(readers.is_empty() && writers.is_empty() && fifo.is_empty());
    });
}

#[test]
fn last_ticket_refresh_and_close_need_no_new_registration() {
    loom::model(|| {
        let mut q = BTreeMap::new();
        let mut next = u128::MAX - 1;
        let mut ticket = None;
        assert_eq!(
            poll_retry(&mut q, &mut next, &mut ticket, 1, false),
            (false, None)
        );
        assert_eq!(next, u128::MAX);
        let shared = Arc::new(Mutex::new((q, false)));
        let peer = shared.clone();
        let close = thread::spawn(move || {
            let mut state = peer.lock().unwrap();
            assert!(seal(&mut state.1));
            detach(&mut state.0)
        });
        let refreshed = {
            let mut state = shared.lock().unwrap();
            let ready = state.1;
            poll_retry(&mut state.0, &mut next, &mut ticket, 2, ready)
        };
        let detached = close.join().unwrap();
        if refreshed.0 {
            assert_eq!(refreshed.1, Some(2));
            assert_eq!(detached[&(u128::MAX - 1)], 1);
        } else {
            assert_eq!(refreshed.1, Some(1));
            assert_eq!(detached[&(u128::MAX - 1)], 2);
            assert_eq!(
                poll_retry(
                    &mut shared.lock().unwrap().0,
                    &mut next,
                    &mut ticket,
                    3,
                    true
                ),
                (true, Some(3))
            );
        }
        assert!(ticket.is_none());
        assert_eq!(next, u128::MAX);
        assert!(shared.lock().unwrap().0.is_empty());
    });
}

#[test]
fn delayed_signal_can_outlive_close_and_an_empty_wait_set() {
    use loom::sync::Condvar;
    loom::model(|| {
        let pair = Arc::new((Mutex::new((VecDeque::new(), false, 0usize)), Condvar::new()));
        let receiver = pair.clone();
        let reader = thread::spawn(move || {
            let mut state = receiver.0.lock().unwrap();
            loop {
                let (fifo, closed, sleepers) = &mut *state;
                if !enroll(sleepers, fifo.len(), *closed) {
                    return consume(fifo, *closed);
                }
                state = receiver.1.wait(state).unwrap();
                resume(&mut state.2);
            }
        });
        let notify = {
            let mut state = pair.0.lock().unwrap();
            commit(&mut state.0, false, 1, 17).unwrap();
            signal(state.2)
        };
        let stolen = {
            let mut state = pair.0.lock().unwrap();
            let value = consume(&mut state.0, false);
            assert!(seal(&mut state.1));
            value
        };
        pair.1.notify_all();
        let received = reader.join().unwrap();
        assert!(matches!(
            (stolen, received),
            (Ok(17), Err(TryRecvError::Closed)) | (Err(TryRecvError::Empty), Ok(17))
        ));
        if notify {
            pair.1.notify_one();
        }
        let state = pair.0.lock().unwrap();
        assert!(state.0.is_empty() && state.1 && state.2 == 0);
    });
}

#[test]
fn close_bypasses_read_reservations_and_returns_unbuilt_inputs() {
    loom::model(|| {
        let shared = Arc::new(Mutex::new((VecDeque::from([7]), false)));
        let other = shared.clone();
        let closer = thread::spawn(move || seal(&mut other.lock().unwrap().1));
        let rejected = {
            let mut state = shared.lock().unwrap();
            let err = admit_input(state.1, 0, 9).unwrap_err();
            if permit_read(state.1, 0) {
                assert_eq!(consume(&mut state.0, true), Ok(7));
                assert_eq!(err, TrySendError::Closed(9));
            } else {
                assert_eq!(err, TrySendError::Full(9));
            }
            err
        };
        assert!(closer.join().unwrap());
        let mut state = shared.lock().unwrap();
        assert!(permit_read(state.1, 0));
        if rejected == TrySendError::Full(9) {
            assert_eq!(consume(&mut state.0, true), Ok(7));
        }
        assert_eq!(consume(&mut state.0, true), Err(TryRecvError::Closed));
    });
}

#[path = "../../src/channel/fair/reservation.rs"]
mod reservation;

#[test]
fn cancelling_an_older_selected_reader_cannot_strand_a_restored_reader() {
    use std::collections::BTreeSet;

    loom::model(|| {
        // Both readers have a retry. The first already lost one race.
        let queue = Arc::new(Mutex::new((
            VecDeque::from([17]),
            BTreeSet::from([0u128]),
            BTreeMap::new(),
        )));
        let owner = queue.clone();
        let cancel = thread::spawn(move || {
            let mut state = owner.lock().unwrap();
            let (items, overdue, waiting) = &mut *state;
            let mut older = Some(0);
            assert!(overdue.remove(&0));
            let (stale, selected) = cancel_retry!(
                abandon(waiting, &mut older),
                retry_ready(false, false, items.len(), 2),
                extract(waiting)
            );
            assert!(stale.is_none());
            selected
        });
        let restored = {
            let mut state = queue.lock().unwrap();
            let (items, overdue, waiting) = &mut *state;
            if reservation::admits(items.len(), overdue.range(..1).count()) {
                assert_eq!(consume(items, false), Ok(17));
                false
            } else {
                assert!(overdue.insert(1));
                assert!(waiting.insert(1, 21).is_none());
                assert!(!reservation::earlier_waiter(first(waiting), 1));
                true
            }
        };
        // Even after the cancellation, a fresh caller cannot take the
        // restored reader's unit between selection and callback delivery.
        {
            let state = queue.lock().unwrap();
            assert_eq!(reservation::unreserved(state.0.len(), state.1.len()), 0);
        }
        let selected = cancel.join().unwrap();
        assert_eq!(selected, restored.then_some((1, 21)));
        let mut state = queue.lock().unwrap();
        let (items, overdue, waiting) = &mut *state;
        if restored {
            assert!(reservation::admits(items.len(), overdue.range(..1).count()));
            assert!(overdue.remove(&1));
            assert_eq!(consume(items, false), Ok(17));
        }
        assert!(items.is_empty() && overdue.is_empty() && waiting.is_empty());
    });
}

#[test]
fn cancellation_racing_a_forwarded_retry_retires_each_observer_once() {
    use std::collections::BTreeSet;

    loom::model(|| {
        // Ticket zero is selected and protected by the only item. Ticket
        // one is asleep again. Ticket two still holds an earlier retry.
        let queue = Arc::new(Mutex::new((
            BTreeSet::from([0u128, 1]),
            BTreeMap::from([(1u128, 11)]),
        )));
        let owner = queue.clone();
        let cancel = thread::spawn(move || {
            let mut state = owner.lock().unwrap();
            let (overdue, waiting) = &mut *state;
            let mut ticket = Some(1);
            assert!(overdue.remove(&1));
            cancel_retry!(
                abandon(waiting, &mut ticket),
                retry_ready(false, false, 1, 2),
                extract(waiting)
            )
        });
        let forwarded = {
            let mut state = queue.lock().unwrap();
            let (overdue, waiting) = &mut *state;
            assert!(!reservation::admits(1, overdue.range(..2).count()));
            assert!(overdue.insert(2));
            assert!(waiting.insert(2, 22).is_none());
            if reservation::earlier_waiter(first(waiting), 2) {
                extract(waiting)
            } else {
                None
            }
        };
        let (withdrawn, successor) = cancel.join().unwrap();
        let state = queue.lock().unwrap();
        assert_eq!(state.0, BTreeSet::from([0, 2]));
        match forwarded {
            Some((1, 11)) => {
                assert_eq!((withdrawn, successor), (None, Some((2, 22))));
                assert!(state.1.is_empty());
            }
            None => {
                assert_eq!((withdrawn, successor), (Some(11), None));
                assert_eq!(state.1, BTreeMap::from([(2, 22)]));
            }
            other => panic!("forwarded the wrong observer {other:?}"),
        }
    });
}

#[path = "../../src/channel/wake_pair.rs"]
mod wake_pair;

#[test]
fn a_detached_reader_callback_cannot_claim_the_cancellation_successor() {
    loom::model(|| {
        let mut fifo = VecDeque::new();
        let mut readers = BTreeMap::from([(0u128, 10), (1, 11)]);
        let mut writers = BTreeMap::from([(1u128, 21)]);
        commit(&mut fifo, false, 2, 7).unwrap();
        let reader = extract(&mut readers);
        assert!(pass_writer(true, fifo.len(), 2));
        let writer = extract(&mut writers);
        let state = Arc::new(Mutex::new((readers, fifo, Vec::new())));
        let dispatch = state.clone();
        let callbacks = thread::spawn(move || {
            wake_pair::deliver(writer, reader, |(id, observer)| {
                dispatch.lock().unwrap().2.push(observer);
                // The guarded callback reports its failure to the adapter.
                (id, observer == 21)
            })
        });
        let successor = {
            let mut guard = state.lock().unwrap();
            let (pending, items, _) = &mut *guard;
            let mut ticket = Some(0);
            let (retired, selected) = cancel_retry!(
                abandon(pending, &mut ticket),
                retry_ready(false, false, items.len(), 2),
                extract(pending)
            );
            assert!(retired.is_none());
            selected.unwrap()
        };
        assert_eq!(successor, (1, 11));
        {
            let mut guard = state.lock().unwrap();
            guard.2.push(successor.1);
            assert_eq!(consume(&mut guard.1, false), Ok(7));
        }
        let receipts = callbacks.join().unwrap();
        assert_eq!(receipts, (Some((1, true)), Some((0, false))));
        let guard = state.lock().unwrap();
        assert!(guard.0.is_empty() && guard.1.is_empty());
        assert!(matches!(
            guard.2.as_slice(),
            [11, 21, 10] | [21, 11, 10] | [21, 10, 11]
        ));
    });
}

#[test]
fn exclusive_replacement_racing_selection_uses_the_live_observer() {
    for writer in [false, true] {
        for closing in [false, true] {
            loom::model(move || {
                let mut q = BTreeMap::new();
                let mut next = u128::MAX - 1;
                let mut old = None;
                assert_eq!(
                    poll_retry(&mut q, &mut next, &mut old, 1, false),
                    (false, None)
                );
                let mut fifo = VecDeque::new();
                if writer {
                    commit(&mut fifo, false, 1, 7).unwrap();
                }
                let shared = Arc::new(Mutex::new((q, fifo, false)));
                let peer = shared.clone();
                let release = thread::spawn(move || {
                    let mut state = peer.lock().unwrap();
                    if closing {
                        assert!(seal(&mut state.2));
                    } else if writer {
                        assert_eq!(consume(&mut state.1, false), Ok(7));
                    } else {
                        commit(&mut state.1, false, 1, 8).unwrap();
                    }
                    extract(&mut state.0).unwrap()
                });

                // The old borrower cannot poll again. Selection may
                // already have detached its registration under the lock.
                let mut ticket;
                let turn = {
                    let mut state = shared.lock().unwrap();
                    ticket = first(&state.0);
                    let ready = retry_ready(writer, state.2, state.1.len(), 1);
                    poll_retry(&mut state.0, &mut next, &mut ticket, 2, ready)
                };
                let (id, callback) = release.join().unwrap();
                assert_eq!(Some(id), old);
                if turn.0 {
                    assert_eq!(callback, 1);
                    assert_eq!(turn.1, Some(2));
                } else {
                    assert_eq!(callback, 2);
                    assert_eq!(turn.1, Some(1));
                    let mut state = shared.lock().unwrap();
                    let ready = retry_ready(writer, state.2, state.1.len(), 1);
                    assert_eq!(
                        poll_retry(&mut state.0, &mut next, &mut ticket, 3, ready),
                        (true, Some(3))
                    );
                }
                assert!(ticket.is_none());
                assert_eq!(next, u128::MAX);
                assert!(shared.lock().unwrap().0.is_empty());
            });
        }
    }
}

#[test]
fn releasing_a_reserved_item_races_sleep_enrollment_and_forwarded_receive() {
    use loom::sync::Condvar;

    loom::model(|| {
        // The only item belongs to selected reader zero. A blocking
        // receiver can arrive on either side of its cancellation.
        let writers = BTreeMap::from([(0, 21)]);
        let initial = (VecDeque::from([7]), 1usize, 0usize, writers);
        let state = Arc::new((Mutex::new(initial), Condvar::new()));
        let other = state.clone();
        let sleeping = thread::spawn(move || {
            let mut guard = other.0.lock().unwrap();
            loop {
                let (fifo, reserved, sleepers, writers) = &mut *guard;
                let free = reservation::unreserved(fifo.len(), *reserved);
                if !enroll(sleepers, free, false) {
                    let before = fifo.len();
                    let item = consume(fifo, false).unwrap();
                    assert!(start_writer(before, 1));
                    return (item, extract(writers));
                }
                guard = other.1.wait(guard).unwrap();
                resume(&mut guard.2);
            }
        });
        let (notify, selected) = {
            let mut guard = state.0.lock().unwrap();
            let (fifo, reserved, sleepers, _) = &mut *guard;
            let mut readers = BTreeMap::from([(1, 11)]);
            let mut ticket = Some(0);
            *reserved -= 1;
            let (old, forward) = cancel_retry!(
                abandon(&mut readers, &mut ticket),
                retry_ready(false, false, fifo.len(), 1),
                extract(&mut readers)
            );
            assert!(old.is_none() && ticket.is_none());
            let free = reservation::unreserved(fifo.len(), *reserved);
            (signal(*sleepers) && free > 0, forward)
        };
        if notify {
            state.1.notify_one();
        }
        assert_eq!(selected, Some((1, 11)));

        // Deliver the forwarded wake. If it wins, only its writer
        // callback can supply the next item to the blocking receiver.
        let won = {
            let mut guard = state.0.lock().unwrap();
            let (fifo, _, _, writers) = &mut *guard;
            let before = fifo.len();
            if let Ok(item) = consume(fifo, false) {
                assert_eq!(item, 7);
                assert!(start_writer(before, 1));
                assert_eq!(extract(writers), Some((0, 21)));
                true
            } else {
                false
            }
        };
        if won {
            let notify = {
                let mut guard = state.0.lock().unwrap();
                commit(&mut guard.0, false, 1, 8).unwrap();
                signal(guard.2)
            };
            if notify {
                state.1.notify_one();
            }
        }
        let received = sleeping.join().unwrap();
        if won {
            assert_eq!(received, (8, None));
        } else {
            assert_eq!(received, (7, Some((0, 21))));
        }
        let guard = state.0.lock().unwrap();
        assert_eq!(guard.2, 0);
        assert!(guard.0.is_empty() && guard.3.is_empty());
    });
}

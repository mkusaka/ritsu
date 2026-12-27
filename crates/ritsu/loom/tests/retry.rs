//! Run actual FIFO and B-tree transitions under one Loom mutex.
//! Compare late cancellation against a competing unregistered caller.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::{BTreeMap, VecDeque};
include!("../../src/primitives/wait_steps.rs");
include!("../../src/channel_steps.rs");
include!("../../src/writer_steps.rs");
include!("../../src/retry_steps.rs");
include!("../../src/channel/drop_retry.rs");
macro_rules! run {
    ($($i:item)*) => { $(#[allow(dead_code)] $i)* };
}
wait_steps!(run);
ticket_map!(run);
channel_steps!(run);
writer_steps!(run);
retry_steps!(run);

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

include!("../../src/primitives/grant_steps.rs");
include!("../../src/primitives/subscription_steps.rs");
grant_steps!(run);
subscription_steps!(run);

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

include!("../../src/retire_fifo.rs");
retire_fifo!(run);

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

include!("../../src/sleeper_steps.rs");
sleeper_steps!(run);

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

include!("../../src/channel/retry_role.rs");
retry_role!(run);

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

include!("../../src/channel/suspension.rs");
suspension!(run);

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

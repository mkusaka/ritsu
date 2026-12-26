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
        let removed = withdraw(&mut self.pending, 0);
        if removed.is_none() {
            let i = self.owed.iter().position(|&v| v == 0).unwrap();
            self.owed.swap_remove(i);
        }
        if transfer_retry(
            removed.is_some(),
            retry_ready(writer, false, self.values.len(), 2),
        ) {
            self.select();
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

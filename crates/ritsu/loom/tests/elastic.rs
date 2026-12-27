//! A job and its semaphore place move together across the pool lock.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::VecDeque;
#[path = "../../src/blocking/elastic_steps.rs"]
mod steps;
use steps::*;

#[test]
fn file_and_resolver_never_borrow_the_general_queue() {
    for refused in [false, true] {
        loom::model(move || {
            let slots = Arc::new([0, 1, 2].map(|_| Mutex::new(VecDeque::new())));
            let other = slots.clone();
            let worker = thread::spawn(move || {
                let general = route(Class::General, &other[0], &other[1], &other[2]);
                let mut queue = general.lock().unwrap();
                if !refused {
                    offer_job(&mut queue, 0);
                }
            });
            let publish = |class, id| {
                let slot = route(class, &slots[0], &slots[1], &slots[2]);
                offer_job(&mut slot.lock().unwrap(), id);
            };
            publish(Class::File, 1);
            publish(Class::Resolver, 2);
            worker.join().unwrap();
            for (id, slot) in slots.iter().enumerate() {
                let expected = (id != 0 || !refused).then_some(id);
                assert_eq!(take_job(&mut slot.lock().unwrap()), expected);
            }
        });
    }
}

#[test]
fn timeout_cannot_strand_an_accepted_job() {
    for refused in [false, true] {
        loom::model(move || {
            let pool = Arc::new(Mutex::new((VecDeque::new(), (1, 1))));
            let idle = pool.clone();
            let timeout = thread::spawn(move || {
                let mut state = idle.lock().unwrap();
                if timeout_exit(true, state.0.is_empty()) {
                    let (threads, idle) = state.1;
                    state.1 = retired_counts(threads, idle);
                }
            });
            let rejected = {
                let mut state = pool.lock().unwrap();
                let (threads, idle) = state.1;
                let grow = needs_worker(state.0.len(), idle, threads, 1);
                if grow && refused {
                    assert_eq!(threads, 0);
                    Some((17, 9))
                } else {
                    if grow {
                        state.1 = started_counts(threads, idle);
                    }
                    offer_job(&mut state.0, (17, 9));
                    None
                }
            };
            timeout.join().unwrap();
            let mut state = pool.lock().unwrap();
            if let Some(entry) = rejected {
                assert_eq!(entry, (17, 9));
                assert_eq!(state.1, (0, 0));
            } else {
                assert_eq!(state.1, (1, 1));
                assert_eq!(take_job(&mut state.0), Some((17, 9)));
            }
            assert!(take_job(&mut state.0).is_none());
        });
    }
}

#[test]
fn raising_a_limit_races_the_first_submission() {
    loom::model(|| {
        // One busy worker and no idle capacity.
        let state = Arc::new(Mutex::new((0, 0, 1, 1)));
        let other = state.clone();
        let resize = thread::spawn(move || {
            let mut state = other.lock().unwrap();
            state.3 = 2;
            let n = backlog(state.0, state.1, state.2, state.3);
            state.1 += n;
            state.2 += n;
        });
        {
            let mut state = state.lock().unwrap();
            if needs_worker(state.0, state.1, state.2, state.3) {
                (state.2, state.1) = started_counts(state.2, state.1);
            }
            state.0 += 1;
        }
        resize.join().unwrap();
        assert_eq!(*state.lock().unwrap(), (1, 1, 2, 2));
    });
}

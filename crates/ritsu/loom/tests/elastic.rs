//! A job and its semaphore place move together across the pool lock.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::VecDeque;
include!("../../src/blocking/elastic_steps.rs");
macro_rules! run { ($($item:item)*) => { $($item)* }; }
elastic_steps!(run);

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

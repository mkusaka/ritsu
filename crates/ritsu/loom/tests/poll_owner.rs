use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
include!("../../src/io/poll_steps.rs");
macro_rules! items { ($($item:item)*)=>{$($item)*}; }
poll_steps!(items);

#[test]
fn cancelled_snapshot_never_selects_a_later_wait() {
    loom::model(|| {
        let live = Arc::new(Mutex::new(BTreeMap::from([(1u64, 7u8)])));
        let peer = live.clone();
        let wake = thread::spawn(move || retire(&mut peer.lock().unwrap(), 1));
        let cancel = retire(&mut live.lock().unwrap(), 1);
        let next = poll_key(1).unwrap();
        live.lock().unwrap().insert(next, 9);
        let selected = wake.join().unwrap();
        assert_ne!(selected.is_some(), cancel.is_some());
        assert_eq!(cancel.or(selected), Some(7));
        assert_eq!(retire(&mut live.lock().unwrap(), next), Some(9));
    });
}

#[test]
fn failure_vs_cancel_and_registration() {
    loom::model(|| {
        let state = Arc::new(Mutex::new((false, BTreeMap::from([(1u64, 7u8)]))));
        let peer = state.clone();
        let failure = thread::spawn(move || {
            let mut guard = peer.lock().unwrap();
            let (stopped, live) = &mut *guard;
            fail_poll(stopped, live)
        });
        let accepted = {
            let mut guard = state.lock().unwrap();
            if guard.0 {
                false
            } else {
                guard.1.insert(2, 9);
                true
            }
        };
        let cancelled = retire(&mut state.lock().unwrap().1, 1);
        let mut batch = failure.join().unwrap();
        let failed = retire(&mut batch, 1);
        assert_ne!(cancelled.is_some(), failed.is_some());
        assert_eq!(retire(&mut batch, 2), accepted.then_some(9));
        let guard = state.lock().unwrap();
        assert!(guard.0 && guard.1.is_empty() && batch.is_empty());
    });
}

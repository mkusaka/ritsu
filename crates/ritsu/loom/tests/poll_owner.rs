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

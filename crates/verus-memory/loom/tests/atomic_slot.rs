use loom::{sync, thread};
use sync::Arc;
mod slot {
    include!("support/slot.rs");
}
use slot::AtomicSlot;

#[test]
fn two_publishers_transfer_one_value_and_return_the_other() {
    loom::model(|| {
        let cell = Arc::new(AtomicSlot::new());
        let remote = cell.clone();
        let worker = thread::spawn(move || remote.try_push(1u8));
        let local = cell.try_push(2u8);
        match (worker.join().unwrap(), local, cell.try_pop()) {
            (Ok(()), Err(2), Some(1)) | (Err(1), Ok(()), Some(2)) => {}
            _ => panic!("lost ownership"),
        }
        assert_eq!(cell.try_pop(), None);
    })
}

#[test]
fn consumer_racing_reuse_cannot_duplicate_or_overwrite() {
    loom::model(|| {
        let cell = Arc::new(AtomicSlot::new());
        cell.try_push(1u8).unwrap();
        let remote = cell.clone();
        let worker = thread::spawn(move || remote.try_pop());
        let first = cell.try_pop();
        let offered = cell.try_push(2u8);
        let second = worker.join().unwrap();
        let mut values = Vec::new();
        values.extend(first);
        values.extend(second);
        values.extend(offered.err());
        values.extend(cell.try_pop());
        values.sort();
        assert_eq!(values, [1, 2]);
        assert!(cell.try_pop().is_none());
    })
}

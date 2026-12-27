#![cfg(target_has_atomic = "8")]
use std::{
    cell::Cell,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
};
use verus_memory::AtomicSlot;

#[test]
fn send_only_boxed_value_survives_reuse() {
    let slot = AtomicSlot::new();
    for i in 0..8 {
        thread::scope(|scope| {
            scope.spawn(|| slot.try_push(Box::new(Cell::new(i))).unwrap());
        });
        let rejected = slot.try_push(Box::new(Cell::new(i + 1))).unwrap_err();
        assert_eq!(rejected.get(), i + 1);
        assert_eq!(slot.try_pop().unwrap().get(), i);
        assert!(slot.try_pop().is_none());
    }
}

#[test]
fn each_claim_and_the_final_drop_destroy_one_value() {
    struct Token(Arc<AtomicUsize>);
    impl Drop for Token {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let count = Arc::new(AtomicUsize::new(0));
    let slot = AtomicSlot::default();
    let rounds = if cfg!(miri) { 4 } else { 1024 };
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..rounds {
                    let _ = slot.try_push(Token(count.clone()));
                    drop(slot.try_pop());
                }
            });
        }
    });
    drop(slot.try_pop());
    assert_eq!(count.load(Ordering::SeqCst), 4 * rounds);
    assert!(slot.try_push(Token(count.clone())).is_ok());
    drop(slot);
    assert_eq!(count.load(Ordering::SeqCst), 4 * rounds + 1);
}

#[test]
fn rejected_drop_can_pop_refill_and_unwind() {
    struct Item(u8, Option<Box<dyn FnOnce() + Send>>);
    impl Drop for Item {
        fn drop(&mut self) {
            if let Some(callback) = self.1.take() {
                callback();
            }
        }
    }

    let slot = Arc::new(AtomicSlot::<Item>::new());
    let refill = Arc::downgrade(&slot);
    let first = Item(
        1,
        Some(Box::new(move || {
            let slot = refill.upgrade().unwrap();
            assert!(slot.try_push(Item(2, None)).is_ok());
            panic!("after refill");
        })),
    );
    assert!(slot.try_push(first).is_ok());

    let take = slot.clone();
    let probe = Item(
        0,
        Some(Box::new(move || {
            let previous = take.try_pop().unwrap();
            assert_eq!(previous.0, 1);
            drop(previous);
        })),
    );
    let rejected = slot.try_push(probe).unwrap_err();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(rejected)));
    let reason = panic.unwrap_err();
    assert_eq!(reason.downcast_ref::<&str>(), Some(&"after refill"));
    assert_eq!(slot.try_pop().unwrap().0, 2);
    assert!(slot.try_pop().is_none());
}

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

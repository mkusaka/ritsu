//! Borrow the poller's reference, using the standard Arc raw-waker vtable.
use std::{
    mem::ManuallyDrop,
    sync::Arc,
    task::{Wake, Waker},
};

#[allow(unsafe_code)]
pub(super) fn with<T: Wake + Send + Sync + 'static, R>(
    task: &Arc<T>,
    poll: impl FnOnce(&Waker) -> R,
) -> R {
    // SAFETY: lend the pointer, not another strong count. The standard Arc
    // conversion only builds a raw waker; it neither allocates nor decrements.
    // Only &Waker escapes into poll, never the copy, even on unwind. Its
    // vtable clones real owners and wake_by_ref borrows the live poll Arc.
    let borrowed = ManuallyDrop::new(Waker::from(unsafe { std::ptr::read(task) }));
    poll(&borrowed)
}

#[cfg(all(test, not(ritsu_model)))]
#[test]
fn only_clones_charge_the_task_even_across_unwind() {
    struct Check;
    impl Wake for Check {
        fn wake(self: Arc<Self>) {
            assert_eq!(Arc::strong_count(&self), 1);
        }
        fn wake_by_ref(self: &Arc<Self>) {
            assert_eq!(Arc::strong_count(self), 1);
        }
    }
    let task = Arc::new(Check);
    let weak = Arc::downgrade(&task);
    let clone = with(&task, |w| {
        assert_eq!(Arc::strong_count(&task), 1);
        w.wake_by_ref();
        let owned = w.clone();
        // will_wake can report false for identical wakes in different codegen units.
        assert_eq!(w.data(), Arc::as_ptr(&task).cast());
        assert_eq!(owned.data(), w.data());
        assert_eq!(Arc::strong_count(&task), 2);
        owned
    });
    assert!(std::panic::catch_unwind(|| with(&task, |w| {
        let _owned = w.clone();
        panic!("unwind poll");
    }))
    .is_err());
    assert_eq!(Arc::strong_count(&task), 2);
    drop(task);
    std::thread::spawn(move || {
        clone.wake_by_ref();
        clone.wake();
    })
    .join()
    .unwrap();
    assert!(weak.upgrade().is_none());
}

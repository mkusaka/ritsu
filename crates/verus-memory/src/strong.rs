// Immutable strong ownership. The only counter writes after allocation
// are successful checked increments and release RMWs. No weak upgrades,
// mutation, public constructors from raw pointers or explicit destruction.
use super::sync::atomic::{AtomicUsize, Ordering};
use std::{marker::PhantomData, ops::Deref, ptr::NonNull};

include!("strong_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
strong_steps!(rust_items);
include!("anchor_steps.rs");
anchor_steps!(rust_items);

struct Allocation<T> {
    owners: AtomicUsize,
    value: T,
}

/// A shared owning reference without weak handles. Each live reference
/// contributes one strong credit. The final releaser drops the value.
/// Cycles or forgotten handles retain their allocation.
///
/// ```compile_fail
/// use verus_memory::Strong;
/// let local = Strong::new(std::cell::Cell::new(0));
/// std::thread::spawn(move || local.set(1));
/// ```
pub struct Strong<T> {
    ptr: NonNull<Allocation<T>>,
    ownership: PhantomData<Box<Allocation<T>>>,
}

// SAFETY: destructors may run on a different thread (T: Send), and
// dereference exposes only shared references (T: Sync). The sole shared
// mutation of the allocation header is through its atomic counter.
#[allow(unsafe_code)]
unsafe impl<T: Send + Sync> Send for Strong<T> {}
// SAFETY: a shared Strong can be cloned and sent. Both bounds apply.
#[allow(unsafe_code)]
unsafe impl<T: Send + Sync> Sync for Strong<T> {}

impl<T> Strong<T> {
    /// Momentary count of all physical credits. Concurrent owners may change it.
    pub fn strong_count(&self) -> usize {
        self.allocation().owners.load(Ordering::Acquire)
    }

    /// Consume one physical credit only when at least two will remain.
    /// On failure the caller still owns the original credit.
    pub(super) fn release_if_shared(self) -> Result<(), Self> {
        let owners = &self.allocation().owners;
        let previous = owners.load(Ordering::Relaxed);
        if let Some(next) = shared_release(previous) {
            if owners
                .compare_exchange(previous, next, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                // The CAS already consumed this handle. Running Drop would
                // debit it twice. Never dereference the allocation again.
                std::mem::forget(self);
                return Ok(());
            }
        }
        Err(self)
    }

    pub fn new(value: T) -> Self {
        let allocation = Box::new(Allocation {
            owners: AtomicUsize::new(1),
            value,
        });
        Self {
            ptr: NonNull::new(Box::into_raw(allocation)).unwrap(),
            ownership: PhantomData,
        }
    }

    #[allow(unsafe_code)]
    fn allocation(&self) -> &Allocation<T> {
        // SAFETY: construction grants one credit. Cloning first obtains
        // another. The borrow prevents consuming this handle's credit
        // before the returned reference expires.
        unsafe { self.ptr.as_ref() }
    }
}

impl<T> Clone for Strong<T> {
    fn clone(&self) -> Self {
        let count = &self.allocation().owners;
        let mut previous = count.load(Ordering::Relaxed);
        loop {
            let next = retained(previous).expect("strong count exhausted");
            match count.compare_exchange(previous, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => {
                    return Self {
                        ptr: self.ptr,
                        ownership: PhantomData,
                    }
                }
                Err(actual) => previous = actual,
            }
        }
    }
}

impl<T> Deref for Strong<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.allocation().value
    }
}

impl<T> Drop for Strong<T> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // No access through the allocation reference after this RMW.
        let previous = self.allocation().owners.fetch_sub(1, Ordering::AcqRel);
        if owns_allocation(previous) {
            // SAFETY: only the 1 -> 0 transition can arrive here. No
            // outstanding credit can now reach the box and no handle
            // can be created from zero. All preceding release RMWs are
            // observed via their release sequences. Reconstruct exactly
            // the sized allocation from new, using the same provenance.
            unsafe { drop(Box::from_raw(self.ptr.as_ptr())) };
        }
    }
}

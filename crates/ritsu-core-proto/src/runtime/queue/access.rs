//! Preserve the queue proof's exclusive visit, without an owner RMW.
#![allow(unsafe_code)]
use crate::sys::{
    sync::atomic::{fence, AtomicBool, Ordering::*},
    thread,
};
#[cfg(ritsu_model = "loom")]
use loom::cell::{MutPtr, UnsafeCell};
#[cfg(not(ritsu_model = "loom"))]
use std::cell::UnsafeCell;
use std::{
    cell::Cell,
    ops::{Deref, DerefMut},
    sync::{Arc, OnceLock},
};

#[path = "reserve.rs"]
mod reserve;
use reserve::Claims;

pub(super) struct Access<T> {
    claims: Claims,
    key: OnceLock<Arc<()>>,
    data: UnsafeCell<T>,
}

// SAFETY: a visit transfers exclusive access, never a shared reference to T.
// The single local key and the peer CAS serialize each side; see reserve.rs.
unsafe impl<T: Send> Sync for Access<T> {}

/// Not Clone or Sync. The identity survives a move of the queue or the owner.
pub(super) struct Owner {
    key: Arc<()>,
    active: Cell<bool>,
}

pub(super) struct Visit<'a, T> {
    data: &'a mut T,
    // End the checked access before publishing the release, also on unwind.
    #[cfg(ritsu_model = "loom")]
    _tracked: MutPtr<T>,
    _release: ReleaseVisit<'a>,
}

struct ReleaseVisit<'a> {
    claims: &'a Claims,
    owner: Option<&'a Owner>,
}

impl Drop for ReleaseVisit<'_> {
    fn drop(&mut self) {
        self.claims.finish(self.owner.is_some());
        if let Some(owner) = self.owner {
            owner.active.set(false);
        }
    }
}

impl<T> Deref for Visit<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.data
    }
}

impl<T> DerefMut for Visit<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.data
    }
}

#[cfg(all(test, not(ritsu_model)))]
#[test]
fn local_visits_exclude_foreign_keys_reentry_and_peers() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let q = Access::new(0);
    let owner = q.bind();
    let foreign = Access::new(0).bind();
    assert!(catch_unwind(AssertUnwindSafe(|| q.bind())).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| q.local(&foreign, || {}))).is_err());
    let mut visit = q.local(&owner, || panic!());
    assert!(catch_unwind(AssertUnwindSafe(|| q.local(&owner, || {}))).is_err());
    assert!(q.try_lock().is_err());
    *visit = 7;
    drop(visit);
    assert_eq!(*q.try_lock().unwrap(), 7);
}

impl<T> Access<T> {
    pub(super) fn new(data: T) -> Self {
        Self {
            claims: Claims {
                local: AtomicBool::new(false),
                peer: AtomicBool::new(false),
            },
            key: OnceLock::new(),
            data: UnsafeCell::new(data),
        }
    }

    pub(super) fn bind(&self) -> Owner {
        let key = Arc::new(());
        self.key.set(key.clone()).expect("one queue owner");
        Owner {
            key,
            active: Cell::new(false),
        }
    }

    pub(super) fn local<'a>(&'a self, owner: &'a Owner, busy: impl FnOnce()) -> Visit<'a, T> {
        assert!(Arc::ptr_eq(self.key.get().unwrap(), &owner.key));
        assert!(!owner.active.replace(true), "nested local queue visit");
        if self.claims.announce() {
            return self.visit(Some(owner));
        }
        owner.active.set(false);
        busy();
        self.peer(|| {})
    }

    pub(super) fn peer(&self, busy: impl FnOnce()) -> Visit<'_, T> {
        let mut reserved = self.claims.reserve();
        if !reserved || !self.claims.ready() {
            busy();
            while !reserved {
                thread::yield_now();
                reserved = self.claims.reserve();
            }
            while !self.claims.ready() {
                thread::yield_now();
            }
        }
        self.visit(None)
    }

    #[cfg(not(ritsu_model))]
    pub(super) fn try_lock(&self) -> Result<Visit<'_, T>, ()> {
        if !self.claims.reserve() {
            return Err(());
        }
        if !self.claims.ready() {
            self.claims.finish(false);
            return Err(());
        }
        Ok(self.visit(None))
    }

    fn visit<'a>(&'a self, owner: Option<&'a Owner>) -> Visit<'a, T> {
        let release = ReleaseVisit {
            claims: &self.claims,
            owner,
        };
        #[cfg(ritsu_model = "loom")]
        let tracked = self.data.get_mut();
        #[cfg(ritsu_model = "loom")]
        let ptr = tracked.with(|ptr| ptr);
        #[cfg(not(ritsu_model = "loom"))]
        let ptr = self.data.get();
        Visit {
            // SAFETY: private callers hold the unique announcement or reservation
            // through ReleaseVisit. Reborrows cannot escape the visit.
            data: unsafe { &mut *ptr },
            #[cfg(ritsu_model = "loom")]
            _tracked: tracked,
            _release: release,
        }
    }
}

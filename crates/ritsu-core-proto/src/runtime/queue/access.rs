//! Preserve the queue proof's exclusive visit, without an owner RMW.
#![allow(unsafe_code)]
use crate::sys::{
    sync::{
        atomic::{fence, AtomicBool, Ordering::*},
        Mutex,
    },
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
    retry: Mutex<()>,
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
    // A reference here would be protected for the whole drop call, past release.
    data: *mut T,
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
        // SAFETY: the reservation keeps the cell live and excludes other visits.
        unsafe { &*self.data }
    }
}

impl<T> DerefMut for Visit<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: exclusive reborrow of the visit ends before release.
        unsafe { &mut *self.data }
    }
}

#[cfg(all(test, not(ritsu_model)))]
#[test]
fn release_allows_reentry_before_the_call_returns() {
    fn handoff(q: &Access<u32>, first: Visit<'_, u32>) {
        drop(first);
        *q.peer(|| panic!()) += 1;
    }
    let q = Access::new(0);
    let owner = q.bind();
    handoff(&q, q.local(&owner, || panic!()));
    assert_eq!(*q.local(&owner, || panic!()), 1);
}

#[cfg(all(test, not(ritsu_model)))]
#[test]
fn a_retry_cannot_block_the_peer_ahead_of_it() {
    let q = Access::new(0);
    let owner = q.bind();
    let first = q.local(&owner, || panic!());
    let last = q.peer(|| {
        drop(first);
        *q.try_lock().expect("the retry must hold no reservation") = 1;
    });
    assert_eq!(*last, 1);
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
            retry: Mutex::new(()),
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
        if let Ok(visit) = self.try_lock() {
            return visit;
        }
        busy();
        // Only one waiter retries. Never wait for this gate with a reservation.
        let _retry = self.retry.lock().unwrap();
        while !self.claims.reserve() {
            thread::yield_now();
        }
        while !self.claims.ready() {
            thread::yield_now();
        }
        self.visit(None)
    }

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
            data: ptr,
            #[cfg(ritsu_model = "loom")]
            _tracked: tracked,
            _release: release,
        }
    }
}

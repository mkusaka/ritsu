use super::{sync::Mutex, Strong};
use std::ops::Deref;

include!("weak_steps.rs");
include!("upgrade_steps.rs");
macro_rules! items { ($($i:item)*) => { $($i)* }; }
weak_steps!(items);

type Anchor<T> = Strong<Mutex<Option<Strong<T>>>>;

/// Shared ownership with explicit downgrade support.
///
/// Two allocations keep ordinary Strong users free of weak-count state.
/// Dereference and cloning need no lock. Upgrade and final detachment
/// serialize on the anchor. No access exposes its internal Strong.
pub struct StrongWithWeak<T> {
    owner: Option<Strong<T>>,
    anchor: Anchor<T>,
}

/// A non-owning handle. The payload can be destroyed while these exist.
pub struct Weak<T> {
    anchor: Anchor<T>,
}

impl<T> StrongWithWeak<T> {
    /// Allocate a value with one owner.
    pub fn new(value: T) -> Self {
        let owner = Strong::new(value);
        let anchor = anchor_start!(
            owner.clone(),
            entry,
            Mutex::new(entry),
            cell,
            Strong::new(cell),
        );
        Self {
            owner: Some(owner),
            anchor,
        }
    }
    /// Create a handle that does not keep the value alive.
    pub fn downgrade(&self) -> Weak<T> {
        Weak {
            anchor: self.anchor.clone(),
        }
    }
}

impl<T> StrongWithWeak<T> {
    // The only production caller retains the same payload. A failed
    // second retain unwinds the provisional anchor before propagation.
    fn clone_with(&self, retain: impl FnOnce(&Strong<T>) -> Strong<T>) -> Self {
        let (anchor, owner) =
            upgrade_pair!(self.owner, payload, self.anchor.clone(), retain(payload))
                .expect("active owner");
        Self {
            anchor,
            owner: Some(owner),
        }
    }
}

impl<T> Clone for StrongWithWeak<T> {
    fn clone(&self) -> Self {
        self.clone_with(Strong::clone)
    }
}

impl<T> Deref for StrongWithWeak<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.owner.as_deref().expect("active owner")
    }
}

impl<T> Drop for StrongWithWeak<T> {
    fn drop(&mut self) {
        let owner = self.owner.take().expect("active owner");
        release_or_lock!(
            owner.release_if_shared(),
            (),
            active => release_locked(&self.anchor, active, Strong::strong_count),
        )
    }
}

// A failed fast probe preserves both credits. While waiting for the
// lock, an upgrade can make this a nonfinal release again.
fn release_locked<T>(
    anchor: &Anchor<T>,
    owner: Strong<T>,
    observe: impl FnOnce(&Strong<T>) -> usize,
) {
    let mut slot = anchor.lock().unwrap_or_else(|poison| poison.into_inner());
    // The anchor retains the payload during the decrement. Concurrent
    // fast releases leave at least two credits. Only the locked path
    // can reach one, at which point no clone source remains.
    drop(owner);
    detach_then_unlock!(
        observe(slot.as_ref().expect("active anchor")),
        &mut slot,
        drop(slot),
        // A reentrant destructor must see an unlocked, closed anchor.
        last => drop(last),
    );
}

impl<T> Weak<T> {
    /// Returns None permanently after the last active owner detaches.
    pub fn upgrade(&self) -> Option<StrongWithWeak<T>> {
        self.upgrade_with(Strong::clone)
    }

    fn upgrade_with(
        &self,
        retain: impl FnOnce(&Strong<T>) -> Strong<T>,
    ) -> Option<StrongWithWeak<T>> {
        let slot = self
            .anchor
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let (anchor, owner) = upgrade_pair!(slot, payload, self.anchor.clone(), retain(payload))?;
        Some(StrongWithWeak {
            owner: Some(owner),
            anchor,
        })
    }
}
impl<T> Clone for Weak<T> {
    fn clone(&self) -> Self {
        Self {
            anchor: self.anchor.clone(),
        }
    }
}

// Run under both the crate test harness and Loom's instrumented atomics.
#[cfg(test)]
pub(super) fn check_partial_clone(guarded: bool) {
    if guarded {
        check_poisoned_detach();
    }
    let source = StrongWithWeak::new(7);
    let weak = source.downgrade();
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let fault = |payload: &Strong<i32>| -> Strong<i32> {
            assert_eq!(payload.strong_count(), 2);
            assert_eq!(source.anchor.strong_count(), 3);
            panic!("injected payload retain failure");
        };
        if guarded {
            drop(weak.upgrade_with(fault));
        } else {
            drop(source.clone_with(fault));
        }
    }));
    let Err(reason) = failed else {
        panic!("injection bypassed")
    };
    assert_eq!(
        reason.downcast_ref::<&str>(),
        Some(&"injected payload retain failure")
    );
    assert_eq!(weak.anchor.strong_count(), 2);
    let peer = weak.upgrade().unwrap();
    assert_eq!(*peer, 7);
    drop((peer, source));
    assert!(weak.upgrade().is_none());
    assert_eq!(weak.anchor.strong_count(), 1);
}

#[cfg(test)]
pub(super) fn check_takeover() {
    check_interleaving(true);
    check_interleaving(false);
}

#[cfg(test)]
fn check_interleaving(stale: bool) {
    let owner = Strong::new(7);
    let anchor = Strong::new(Mutex::new(Some(owner.clone())));
    let observer = Weak {
        anchor: anchor.clone(),
    };

    // Pause the original destructor immediately after its lost probe.
    let Err(pending) = owner.release_if_shared() else {
        panic!("detached early")
    };
    let replacement = observer.upgrade().expect("not detached yet");
    // Replay both allowed observations across the lock-free retain.
    // This loan must survive both the pending debit and the old
    // owner's anchor field release, even with a stale observation.
    let loan = &*replacement;
    let mut concurrent = None;
    release_locked(&anchor, pending, |held| {
        let before = held.strong_count();
        // Each fast debit must leave the upgrading owner and anchor live.
        for _ in 0..4 {
            let peer = replacement.clone();
            assert_eq!(held.strong_count(), 3);
            drop(peer);
            assert_eq!(held.strong_count(), 2);
        }
        concurrent = Some(replacement.clone());
        if stale {
            before
        } else {
            held.strong_count()
        }
    });
    drop(anchor);
    assert_eq!(observer.anchor.strong_count(), 3);
    assert_eq!(replacement.owner.as_ref().unwrap().strong_count(), 3);
    drop(concurrent);
    assert_eq!(observer.anchor.strong_count(), 2);
    assert_eq!(*loan, 7);
    assert_eq!(replacement.owner.as_ref().unwrap().strong_count(), 2);
    assert!(observer.upgrade().is_some());
    drop(replacement);
    assert!(observer.upgrade().is_none());
    assert_eq!(observer.anchor.strong_count(), 1);
}

// A real guard poisons on unwind. Loom's mutex unwraps poison internally,
// so its companion test injects an early return at the same retain.
#[cfg(test)]
fn check_poisoned_detach() {
    use std::sync::mpsc::sync_channel;

    let owner = Strong::new(7);
    let anchor = Strong::new(Mutex::new(Some(owner.clone())));
    let weak = Weak {
        anchor: anchor.clone(),
    };
    let Err(pending) = owner.release_if_shared() else {
        panic!("the anchor still needs a locked final release")
    };
    let contender = weak.clone();
    let (entered, started) = sync_channel(0);
    let (resume, barrier) = sync_channel(0);
    let worker = std::thread::spawn(move || {
        contender.upgrade_with(|payload| {
            entered.send(payload.strong_count()).unwrap();
            barrier.recv().unwrap();
            panic!("interrupted upgrade");
        })
    });
    let physical = started.recv().unwrap();
    let provisional = anchor.strong_count();
    resume.send(()).unwrap();
    let Err(reason) = worker.join() else {
        panic!("injection bypassed")
    };
    assert_eq!(reason.downcast_ref::<&str>(), Some(&"interrupted upgrade"));
    assert_eq!(physical, 2);
    assert_eq!(provisional, 4);
    assert_eq!(anchor.strong_count(), 2);
    assert!(anchor.lock().is_err());
    release_locked(&anchor, pending, Strong::strong_count);
    drop(anchor);
    assert!(weak.upgrade().is_none());
    assert_eq!(weak.anchor.strong_count(), 1);
}

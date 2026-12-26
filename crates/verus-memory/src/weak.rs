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
        let anchor = Strong::new(Mutex::new(Some(owner.clone())));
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

impl<T> Clone for StrongWithWeak<T> {
    fn clone(&self) -> Self {
        Self {
            anchor: self.anchor.clone(),
            owner: self.owner.clone(),
        }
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
        let Err(owner) = owner.release_if_shared() else {
            return;
        };
        let mut slot = self
            .anchor
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        // The anchor retains the payload during the decrement. Concurrent
        // fast releases leave at least two credits. Only the locked path
        // can reach one, at which point no clone source remains.
        drop(owner);
        let last = detach_then_unlock!(
            slot.as_ref().expect("active anchor").strong_count(),
            &mut slot,
            drop(slot)
        );
        // A destructor can upgrade a weak handle to this allocation.
        // It must see a closed anchor rather than deadlock.
        drop(last);
    }
}

impl<T> Weak<T> {
    /// Returns None permanently after the last active owner detaches.
    pub fn upgrade(&self) -> Option<StrongWithWeak<T>> {
        let slot = self
            .anchor
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let (anchor, owner) = upgrade_pair!(slot, payload, self.anchor.clone(), payload.clone())?;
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

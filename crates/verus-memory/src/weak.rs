use super::{sync::Mutex, Strong};
use std::ops::Deref;

include!("weak_steps.rs");
macro_rules! items { ($($i:item)*) => { $($i)* }; }
weak_steps!(items);

type Anchor<T> = Strong<Mutex<Option<Strong<T>>>>;

/// Shared ownership with explicit downgrade support.
///
/// Two allocations keep ordinary Strong users free of weak-count state.
/// Dereference and cloning need no lock. Upgrade and owner destruction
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
    pub fn new(value: T) -> Self {
        let owner = Strong::new(value);
        let anchor = Strong::new(Mutex::new(Some(owner.clone())));
        Self {
            owner: Some(owner),
            anchor,
        }
    }
    pub fn downgrade(&self) -> Weak<T> {
        Weak {
            anchor: self.anchor.clone(),
        }
    }
}

impl<T> Clone for StrongWithWeak<T> {
    fn clone(&self) -> Self {
        Self {
            owner: self.owner.clone(),
            anchor: self.anchor.clone(),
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
        let mut slot = self
            .anchor
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        // The anchor retains the payload during this decrement. All active
        // decrements are serialized. A concurrent clone needs a live owner,
        // so it cannot add a credit if only the anchor is left.
        drop(self.owner.take());
        let count = slot.as_ref().expect("active anchor").strong_count();
        let last = detach_last(&mut slot, count);
        drop(slot);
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
        let owner = slot.as_ref()?.clone();
        Some(StrongWithWeak {
            owner: Some(owner),
            anchor: self.anchor.clone(),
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

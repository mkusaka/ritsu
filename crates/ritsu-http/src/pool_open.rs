use super::*;
#[path = "capacity_steps.rs"]
mod capacity;
use capacity::{complete, release, reserve, Opening::*};
pub(super) use capacity::{evict, keep_account};

impl capacity::Counter for &AtomicUsize {
    fn read(&self) -> usize {
        self.load(Ordering::Relaxed)
    }
    fn increment(&mut self) {
        self.fetch_add(1, Ordering::Relaxed);
    }
    fn decrement(&mut self) {
        self.fetch_sub(1, Ordering::Relaxed);
    }
}

// The listener counts the connections of an address with these. The Loom test of
// the pool includes this file without a listener, so they are unused there.
impl capacity::Counter for usize {
    fn read(&self) -> usize {
        *self
    }
    fn increment(&mut self) {
        *self += 1;
    }
    fn decrement(&mut self) {
        *self -= 1;
    }
}

/// One more for a count under `limit`, and one less again, with the proved
/// steps of the pool. The caller holds the lock of the count.
#[allow(dead_code)]
pub(crate) fn count_in(count: &mut usize, limit: usize) -> bool {
    matches!(
        reserve(count, limit, || None::<()>),
        capacity::Reservation::Fresh
    )
}

#[allow(dead_code)]
pub(crate) fn count_out(count: &mut usize) {
    release(count);
}

pub(super) struct OriginSlots {
    pub(super) permits: Semaphore,
    pub(super) open: AtomicUsize,
    pub(super) total: Arc<AtomicUsize>,
}

struct Place(Arc<OriginSlots>);
impl Drop for Place {
    fn drop(&mut self) {
        release(&mut &self.0.open);
    }
}

pub(super) struct Opened {
    origin: Place,
}
impl Drop for Opened {
    fn drop(&mut self) {
        release(&mut &*self.origin.0.total);
    }
}

/// Released after returning or closing the connection. The selected
/// waiter owns a permit, not a reservation on a specific idle stream.
pub(super) struct Lease {
    _origin: OwnedPermit,
    /// Keeps the entry of this origin alive.
    pub(super) slots: Arc<OriginSlots>,
    _total: OwnedPermit,
}

impl<S: AsyncRead + AsyncWrite> Pool<S> {
    /// Wait in line for this origin, then in line for the total. No holder
    /// of a total permit waits for an origin, so this cannot deadlock.
    /// Dropping the future gives up both places.
    pub(super) async fn acquire(&self, origin: &Origin) -> Lease {
        let slots = {
            let mut origins = self.origins.lock().unwrap();
            // Without a second owner nobody holds or awaits a permit.
            origins.retain(|_, slots| keep_account(Arc::strong_count(slots)));
            origins
                .entry(origin.clone())
                .or_insert_with(|| {
                    Arc::new(OriginSlots {
                        permits: Semaphore::new(self.max_per_origin),
                        open: AtomicUsize::new(0),
                        total: self.open.clone(),
                    })
                })
                .clone()
        };
        Lease {
            _origin: slots.permits.acquire().await,
            slots,
            _total: self.slots.acquire().await,
        }
    }

    // A lease need not imply a free place: detached streams still count
    // until their destructors return. Never wait for those under the lock.
    pub(super) fn open(&self, origin: &Origin, slots: &Arc<OriginSlots>) -> Option<Opened> {
        let (mut opened, victim, replacement) = self.update(|idle, _| {
            let first = reserve(&mut &slots.open, self.max_per_origin, || {
                evict(idle.get_mut(origin)?)
            });
            match complete(
                first,
                || Place(slots.clone()),
                &mut &*self.open,
                self.max_open,
                || pop_oldest(idle),
            ) {
                Same(Idle { pooled, .. }) => Some((pooled.opened, Some(pooled.connection), None)),
                New(origin) => Some((Opened { origin }, None, None)),
                Replace(Idle { pooled, .. }, place) => {
                    Some((pooled.opened, Some(pooled.connection), Some(place)))
                }
                Refund(_) | Blocked => None,
            }
        })?;
        drop(victim);
        drop(capacity::rebind(&mut opened.origin, replacement));
        Some(opened)
    }
}

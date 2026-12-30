use super::*;
#[path = "capacity_steps.rs"]
mod capacity;
pub(super) use capacity::evict;
use capacity::{release, reserve, Reservation::*};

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

impl<S: AsyncRead + AsyncWrite> Pool<S> {
    // A lease need not imply a free place: detached streams still count
    // until their destructors return. Never wait for those under the lock.
    pub(super) fn open(&self, origin: &Origin, slots: &Arc<OriginSlots>) -> Option<Opened> {
        let (mut opened, victim, replacement) = self.update(|idle, _| {
            let place = match reserve(&mut &slots.open, self.max_per_origin, || {
                evict(idle.get_mut(origin)?)
            }) {
                Fresh => Place(slots.clone()),
                Transfer(Idle { pooled, .. }) => {
                    return Some((pooled.opened, Some(pooled.connection), None))
                }
                Wait => return None,
            };
            match reserve(&mut &*self.open, self.max_open, || pop_oldest(idle)) {
                Fresh => Some((Opened { origin: place }, None, None)),
                Transfer(Idle { pooled, .. }) => {
                    Some((pooled.opened, Some(pooled.connection), Some(place)))
                }
                Wait => None, // Drop the provisional origin place.
            }
        })?;
        drop(victim);
        if let Some(place) = replacement {
            opened.origin = place;
        }
        Some(opened)
    }
}

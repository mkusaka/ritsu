//! One bit for each of many queues, so a consumer can find work, or learn that
//! there is none, without reading every queue.
//!
//! A producer publishes into its queue first and sets the bit second. A set
//! bit can be stale. A clear bit means that a producer has either published
//! nothing since, or not yet reached its own notification.
//!
//! Only the queue's owner clears a bit, after finding the queue empty, and it
//! looks at the queue again afterwards. Both steps are read-modify-writes on
//! one word. If the clear erased a producer's bit it also acquired what that
//! producer published, so the second look finds it. Otherwise the producer's
//! bit comes later and stays set.
//!
//! The parent supplies the atomics. The Loom models compile this file with
//! their own.
use super::atomic::{AtomicU64, Ordering};

const WIDTH: usize = u64::BITS as usize;

pub(crate) struct Marks(Box<[AtomicU64]>);

impl Marks {
    pub(crate) fn new(queues: usize) -> Self {
        let words = queues.div_ceil(WIDTH);
        Self((0..words).map(|_| AtomicU64::new(0)).collect())
    }

    /// Call after publishing and before the fence or token that notifies.
    pub(crate) fn set(&self, queue: usize) {
        self.0[queue / WIDTH].fetch_or(1 << (queue % WIDTH), Ordering::Release);
    }

    pub(crate) fn any(&self) -> bool {
        self.0.iter().any(|w| w.load(Ordering::Acquire) != 0)
    }

    /// The first marked queue from this one on, wrapping around.
    pub(crate) fn next(&self, from: usize) -> Option<usize> {
        let (first, low) = (from / WIDTH, (1 << (from % WIDTH)) - 1);
        let words = self.0.len();
        // The first word is read again at the end for the bits below.
        (0..=words).find_map(|step| {
            let index = (first + step) % words;
            let mut bits = self.0[index].load(Ordering::Acquire);
            if step == 0 {
                bits &= !low;
            } else if step == words {
                bits &= low;
            }
            (bits != 0).then(|| index * WIDTH + bits.trailing_zeros() as usize)
        })
    }

    /// Clear the bit of a queue found empty. Returns true, with the bit set
    /// again, if something arrived in the meantime. Others may have missed
    /// the bit while it was clear.
    pub(crate) fn retire(&self, queue: usize, empty: impl Fn() -> bool) -> bool {
        self.0[queue / WIDTH].fetch_and(!(1 << (queue % WIDTH)), Ordering::AcqRel);
        if empty() {
            return false;
        }
        self.set(queue);
        true
    }
}

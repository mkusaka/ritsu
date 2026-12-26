use super::{
    atomic_slot::LeasedSlot,
    box_queue::{Transfer, Transport},
};

impl<T> Transfer for LeasedSlot<T> {
    type Value = T;
    fn place(&self, value: T) {
        // Only a successful reservation reaches this slot. Retirement
        // consumes the old payload before returning its reservation.
        assert!(
            matches!(self.exchange(Some(value)), Ok(None)),
            "occupied reservation"
        );
    }
    fn remove(&self) -> Option<T> {
        self.exchange(None).ok().flatten()
    }
}

/// Seven inline MPMC cells. No allocation is needed to push or pop.
/// A suspended operation retains one seat, including while its slot
/// is busy. A successful claim moves the payload without calling it.
/// The entire queue scales with the size of the stored value.
///
/// ```compile_fail
/// use verus_memory::InlineQueue;
/// let queue = InlineQueue::new();
/// queue.try_push(std::rc::Rc::new(7)).unwrap();
/// std::thread::spawn(move || queue.try_pop().is_some());
/// ```
pub struct InlineQueue<T>(Transport<LeasedSlot<T>>);
include!("transport_api.rs");
transport_api!(InlineQueue, T);

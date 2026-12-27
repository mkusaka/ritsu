// Consume the exact placement and removal arguments. The exclusive
// slot projection supplies the lease in place of the native wrapper.
macro_rules! inline_queue_items {
    (
        use super::{atomic_slot::LeasedSlot,box_queue::{Transfer,Transport},};
        impl<T> Transfer for LeasedSlot<T> {
            type Value=T;
            fn place(&self,$value:ident:T) {
                assert!(leased_transfer!(place self.exchange($put:expr)),$message:literal);
            }
            fn remove(&self)->Option<T> {
                leased_transfer!(take self.exchange($take:expr))
            }
        }
        $(#[$doc:meta])* pub struct InlineQueue<T>(Transport<LeasedSlot<T>>);
        transport_api!(InlineQueue,T);
    ) => {
        verus! {
        fn place_held<T>(slot:&mut AtomicSlot<T>,$value:T)
            requires old(slot).wf(),old(slot).value().is_none(),
            ensures final(slot).wf(),final(slot).value()==Some($value),
        {
            let placed=slot.exchange_held($put);
            let vacant=leased_transfer!(place placed);
            assert(vacant);
        }
        fn remove_held<T>(slot:&mut AtomicSlot<T>)->(out:T)
            requires old(slot).wf(),old(slot).value().is_some(),
            ensures final(slot).wf(),final(slot).value().is_none(),old(slot).value()==Some(out),
        {
            let removed=slot.exchange_held($take);
            leased_transfer!(take removed).unwrap()
        }
        }
    };
}
include!("../../src/inline_queue.rs");

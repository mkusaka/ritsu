// Relay operations run under the observer or state lock. Return any
// displaced value to the caller for retirement after unlocking.
macro_rules! relay_steps {
    ($wrap:ident) => {
        $wrap! {
            fn relay_swap<T>(slot:&mut T,next:T)->T {
                let mut value=next;
                std::mem::swap(slot,&mut value);
                value
            }

            fn relay_enroll<W>(waiting:&mut BTreeMap<u64,W>,id:u64,waker:W)->Option<W> {
                waiting.insert(id,waker)
            }

            fn relay_remove<W>(waiting:&mut BTreeMap<u64,W>,id:u64)->Option<W> {
                waiting.remove(&id)
            }
        }
    };
}

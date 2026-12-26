// Snapshot identities are never reused within a worker. A late readiness
// record must not consume another waiter for the same descriptor.
macro_rules! poll_steps {
    ($emit:ident) => {
        $emit! {
            fn poll_key(high:u64)->Option<u64>{
                if high==u64::MAX {None} else {Some(high+1)}
            }
            fn retire<T>(live:&mut BTreeMap<u64,T>,id:u64)->Option<T>{
                live.remove(&id)
            }
        }
    };
}

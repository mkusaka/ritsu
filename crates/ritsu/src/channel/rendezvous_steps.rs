// FIFO pairing and payload transfer form a single critical section.
// The sender owns an offer until paired. A paired receiver owns its delivery.
macro_rules! rendezvous_steps {
    ($emit:ident) => {
        $emit! {
            fn deposit<T>(values:&mut BTreeMap<u128,T>, key:u128, value:T) {
                let prior=values.insert(key,value);
                assert!(prior.is_none());
            }
            fn deliver<T,W>(readers:&mut BTreeMap<u128,W>, delivered:&mut BTreeMap<u128,T>, value:T)
                -> Result<W,T> {
                match extract(readers) {
                    Some((id,observer)) => {
                        deposit(delivered,id,value);
                        Ok(observer)
                    }
                    None => Err(value),
                }
            }
            fn accept<T,W>(writers:&mut BTreeMap<u128,W>, offers:&mut BTreeMap<u128,T>)
                -> Option<(W,T)> {
                match extract(writers) {
                    Some((id,observer)) => Some((observer,withdraw(offers,id).unwrap())),
                    None => None,
                }
            }
        }
    };
}

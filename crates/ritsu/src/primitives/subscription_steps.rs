// The future keeps its place on spurious polls. A selected operation can
// consume the retry or rejoin at the back after losing a payload race.
macro_rules! subscription_steps {
    ($emit:ident) => {
        $emit! {
            fn poll_retry<W>(q: &mut BTreeMap<u128,W>, next: &mut u128, ticket: &mut Option<u128>, value: W, ready: bool) -> (bool,Option<W>) {
                let observer = match *ticket {
                    Some(id) => match refresh(q,id,value) {
                        Ok(old) => return (false,Some(old)),
                        Err(unused) => unused,
                    },
                    None => value,
                };
                *ticket = None;
                if ready {
                    (true,Some(observer))
                } else {
                    subscribe(q,next,ticket,observer);
                    (false,None)
                }
            }
        }
    };
}

// Mutex queue transitions. The only outstanding ticket not in the map
// owns the exclusive reservation. Return callbacks to the unlocked caller.
macro_rules! mutex_steps {
    ($emit:ident) => {
        $emit! {
            fn take_unreserved<T>(slot: &mut Option<T>, reserved: bool) -> Option<T> {
                if reserved { None } else { slot.take() }
            }

            fn select_lock<W>(queue: &mut BTreeMap<u128,W>, reserved: &mut bool) -> Option<(u128,W)> {
                let choice = extract(queue);
                *reserved = choice.is_some();
                choice
            }

            fn claim_mutex<'a,T,W>(slot: &mut Option<T>, reserved: &mut bool, queue: &'a BTreeMap<u128,W>,
                                ticket: &mut Option<u128>) -> (Option<T>, Option<&'a W>) {
                if let Some(id) = *ticket {
                    if let Some(prior) = queue.get(&id) {
                        return (None,Some(prior));
                    }
                    if *reserved {
                        *ticket = None;
                        *reserved = false;
                        return (slot.take(),None);
                    }
                }
                (None,None)
            }

            fn poll_lock<T,W>(slot: &mut Option<T>, reserved: &mut bool, queue: &mut BTreeMap<u128,W>,
                         next: &mut u128, ticket: &mut Option<u128>, wake: W) -> (Option<T>,Option<W>) {
                let unused = match *ticket {
                    Some(id) => match refresh(queue,id,wake) {
                        Ok(old) => return (None,Some(old)),
                        Err(current) => {
                            assert!(*reserved);
                            *reserved = false;
                            *ticket = None;
                            current
                        }
                    },
                    None => {
                        if *reserved || slot.is_none() {
                            subscribe(queue,next,ticket,wake);
                            return (None,None);
                        }
                        wake
                    }
                };
                (slot.take(),Some(unused))
            }

            fn cancel_lock<W>(queue: &mut BTreeMap<u128,W>, reserved: &mut bool,
                         ticket: &mut Option<u128>) -> (Option<W>,Option<(u128,W)>) {
                let (removed, transfer) = abandon(queue,ticket);
                let wake = if transfer { select_lock(queue,reserved) } else { None };
                (removed,wake)
            }
        }
    };
}

// Semaphore and Notify share the same serialized queue transitions.
// A selected ticket owns one credit until a poll or drop consumes it.
macro_rules! credit_steps {
    ($emit:ident) => {
        $emit! {
            fn give<W>(q:&mut BTreeMap<u128,W>, free:&mut usize, coalesce:bool) -> Option<(u128,W)> {
                if merge_signal(coalesce,*free) { return None; }
                let (available, handoff) = release_credit(*free,!q.is_empty());
                *free = available;
                if handoff { extract(q) } else { None }
            }

            fn poll_credit<W>(q:&mut BTreeMap<u128,W>, next:&mut u128,
                            ticket:&mut Option<u128>, free:&mut usize, wake:W) -> (bool,Option<W>) {
                match *ticket {
                    Some(id) => match refresh(q,id,wake) {
                        Ok(old) => (false,Some(old)),
                        Err(unused) => {
                            *ticket = None;
                            (true,Some(unused))
                        }
                    },
                    None => {
                        if take_signal(free) {
                            (true,Some(wake))
                        } else {
                            subscribe(q,next,ticket,wake);
                            (false,None)
                        }
                    }
                }
            }

            fn cancel_credit<W>(q:&mut BTreeMap<u128,W>, ticket:&mut Option<u128>,
                        free:&mut usize, coalesce:bool) -> (Option<W>,Option<(u128,W)>) {
                let (removed, transfer) = abandon(q,ticket);
                let wake = if transfer { give(q,free,coalesce) } else { None };
                (removed,wake)
            }
        }
    };
}

// Only completions require budget. Blocked waiters still replace the
// observer, even if a sibling future consumed the last unit.
#[allow(unused_macros)]
macro_rules! credit_budget {
    ($emit:ident) => {
        $emit! {
            fn credit_due<W>(q:&BTreeMap<u128,W>, ticket:Option<u128>, free:usize) -> bool {
                match ticket {
                    Some(id) => !q.contains_key(&id),
                    None => free>0,
                }
            }
        }
    };
}

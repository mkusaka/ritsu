// A token is unique within one fully drained batch.
macro_rules! ring_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn claim_completion<T>(slot: &mut Option<T>, expected: u64, received: u64) -> Option<T> {
                if expected == received { slot.take() } else { None }
            }
        }
    };
}

// The queue has a single owner, no SQPOLL, and no more enter calls.
// A failed enter may have consumed a prefix. A malformed head must
// never authorize early reclamation.
macro_rules! recovery_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn consumed_prefix(total: usize, pending: usize) -> usize {
                if pending <= total { total - pending } else { total }
            }
            fn withdraw<T>(slot: &mut Option<T>, index: usize, consumed: usize) -> Option<T> {
                if index >= consumed { slot.take() } else { None }
            }
        }
    };
}

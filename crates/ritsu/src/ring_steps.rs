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

// The queue has a single owner, no SQPOLL, and no more data submissions.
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

// No normal request uses the marker token. Only a successful final
// completion of our own drain can discharge missing individual CQEs.
macro_rules! fence_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn can_fence(total: usize, consumed: usize, pending: usize) -> bool {
                consumed == total && pending == 0
            }
            fn witnessed(armed: bool, token: u64, result: i32) -> bool {
                armed && token == u64::MAX && result == 0
            }
            fn after_drain<T>(slot: &mut Option<T>, confirmed: bool) -> Option<T> {
                if confirmed { slot.take() } else { None }
            }
        }
    };
}

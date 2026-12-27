// Reuse the same key on retries. Only a first registration advances
// the queue's high-water mark.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(id =>
    requires old(ticket).is_none() ==> *old(next) < u64::MAX,
    ensures *final(ticket) == Some(id),
        old(ticket).is_some() ==> *old(ticket) == Some(id) && *final(next) == *old(next),
        old(ticket).is_none() ==> *final(next) == *old(next) + 1 && id == *final(next),
))]
pub(super) fn assign(next: &mut u64, ticket: &mut Option<u64>) -> u64 {
    match *ticket {
        Some(id) => id,
        None => {
            *next += 1;
            *ticket = Some(*next);
            *next
        }
    }
}

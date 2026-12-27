//! A spurious poll refreshes its observer in place. A selected operation
//! can consume its retry or rejoin at the back after losing a race.
//!
//! The contracts use definitions from proofs/specs/tickets.rs.
#[cfg(verus_only)]
use super::fresh;
use super::{refresh, subscribe};
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

#[cfg_attr(verus_only, verus_spec(out =>
    requires
        btree_map_wf(old(q)), fresh(old(q)@, *old(next)),
        *old(next) < u128::MAX || ready
            || (old(ticket).is_some() && old(q)@.contains_key(old(ticket).unwrap())),
    ensures
        btree_map_wf(final(q)), fresh(final(q)@, *final(next)),
        if old(ticket).is_some() && old(q)@.contains_key(old(ticket).unwrap()) {
            let id = old(ticket).unwrap();
            *final(ticket) == *old(ticket) && *final(next) == *old(next)
                && out == (false, Some(old(q)@[id]))
                && final(q)@ == old(q)@.insert(id, value)
        } else if ready {
            final(ticket).is_none() && *final(next) == *old(next)
                && out == (true, Some(value)) && final(q)@ == old(q)@
        } else {
            *final(ticket) == Some(*old(next)) && *final(next) == *old(next) + 1
                && out == (false, None::<W>) && final(q)@ == old(q)@.insert(*old(next), value)
        },
))]
pub(super) fn poll_retry<W>(
    q: &mut BTreeMap<u128, W>,
    next: &mut u128,
    ticket: &mut Option<u128>,
    value: W,
    ready: bool,
) -> (bool, Option<W>) {
    let observer = match *ticket {
        Some(id) => match refresh(q, id, value) {
            Ok(old) => return (false, Some(old)),
            Err(unused) => unused,
        },
        None => value,
    };
    *ticket = None;
    if ready {
        (true, Some(observer))
    } else {
        subscribe(q, next, ticket, observer);
        (false, None)
    }
}

// Definitions that contracts in src/ use for a value with direct handoff.
verus! {
// Remove the waiter that has waited longest, if there is one.
spec fn selected<W>(before:Map<u128,W>,after:Map<u128,W>,out:Option<(u128,W)>) -> bool {
    match out {
        None => before==Map::<u128,W>::empty() && after==before,
        Some((id,w)) => before.contains_key(id) && before[id]==w
            && after==before.remove(id)
            && forall|j:u128| #[trigger] before.contains_key(j) ==> id<=j,
    }
}

// The ticket still waits. A live ticket that does not owns the value.
spec fn pending<W>(q:Map<u128,W>,ticket:Option<u128>) -> bool {
    ticket.is_some() && q.contains_key(ticket.unwrap())
}
}

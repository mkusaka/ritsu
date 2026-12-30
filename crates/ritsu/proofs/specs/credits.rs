// Definitions that contracts in src/ use for counted permits.
verus! {
// Return one credit. The oldest waiter gets it, or else the free count.
// With merge set, a free credit absorbs the returned one.
pub open spec fn given<W>(q:Map<u128,W>, free:usize, after:Map<u128,W>, current:usize,
                 wake:Option<(u128,W)>, merge:bool) -> bool {
    if merge && free>0 {
        after==q && current==free && wake.is_none()
    } else {
        match wake {
            None => q.is_empty() && after==q && current==free+1,
            Some((id,w)) => current==free && q.contains_key(id) && q[id]==w
                && after==q.remove(id) && forall|k:u128| #[trigger] q.contains_key(k) ==> id<=k,
        }
    }
}

// The ticket still waits. A live ticket that does not has been granted.
pub open spec fn in_queue<W>(q:Map<u128,W>,ticket:Option<u128>) -> bool {
    ticket.is_some() && q.contains_key(ticket.unwrap())
}
}

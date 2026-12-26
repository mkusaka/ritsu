verus! {
// An observer is either installed at a ticket or returned to the caller.
// Cancellation either retires a queued observer or forwards a selected
// retry. Both operations preserve every unrelated observer.
spec fn removal<W>(before:Map<u128,W>,after:Map<u128,W>,wake:Option<(u128,W)>)->bool {
    match wake {
        None=>after==before,
        Some((k,w))=>before.contains_key(k) && before[k]==w && after==before.remove(k)
            && forall|j:u128| #[trigger] before.contains_key(j) ==> k<=j,
    }
}

spec fn watch_change<W>(before:Map<u128,W>,after:Map<u128,W>,key:Option<u128>,
    incoming:Option<W>,retired:Option<W>,wake:Option<(u128,W)>)->bool {
    if let Some(k)=key {
        if before.contains_key(k) || incoming.is_some() {
            &&& wake.is_none()
            &&& retired==if before.contains_key(k) {Some(before[k])} else {None}
            &&& after==if let Some(w)=incoming {before.insert(k,w)} else {before.remove(k)}
        } else {retired.is_none() && removal(before,after,wake)}
    } else {retired==incoming && removal(before,after,wake)}
}
}

// Definitions that contracts in src/ use for a map from tickets to observers.
verus! {
// The next ticket is larger than every waiting one.
spec fn fresh<W>(queue: Map<u128,W>, next:u128) -> bool {
    forall|i:u128| #[trigger] queue.contains_key(i) ==> i < next
}
}

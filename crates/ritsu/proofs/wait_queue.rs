use vstd::prelude::*;
include!("../src/primitives/wait_steps.rs");

macro_rules! checked {
    (fn next_ticket($id:ident: u128) -> Option<u128> $body:block
     fn forward($removed:ident: bool) -> bool $transfer:block) => {
        verus! {
            fn next_ticket($id:u128) -> (out: Option<u128>)
                ensures out.is_none() <==> $id == u128::MAX,
                    out.is_some() ==> out.unwrap() == $id + 1,
            $body
            fn forward($removed:bool) -> (out: bool)
                ensures out == !$removed,
            $transfer
        }
    }
}
wait_steps!(checked);

verus! {
spec fn fresh<W>(queue: Map<u128,W>, next:u128) -> bool {
    forall|i:u128| #[trigger] queue.contains_key(i) ==> i < next
}

// The map interface must insert at a fresh key and remove by identity.
// This proof does not cover the standard B-tree implementation.
proof fn register_then_cancel<W>(before:Map<u128,W>,id:u128,next:u128,value:W)
    requires fresh(before,id), next == id + 1,
    ensures
        !before.contains_key(id),
        fresh(before.insert(id,value),next),
        before.insert(id,value).remove(id) == before,
{
    assert(before.insert(id,value).remove(id) =~= before);
}

fn cancellation<W>(removed:Option<W>, Ghost(pending):Ghost<Map<u128,W>>, Ghost(ticket):Ghost<u128>)
    -> (transfer:bool)
    requires removed.is_some() == pending.contains_key(ticket),
        removed.is_some() ==> removed.unwrap() == pending[ticket],
    ensures transfer == !pending.contains_key(ticket),
{
    forward(removed.is_some())
}
}
fn main(){}

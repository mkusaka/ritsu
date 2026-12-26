//! Scheduler selection checks the same body used in Queue::wait.
use vstd::prelude::*;
include!("../src/turn.rs");
macro_rules! checked {
    ($t:item fn choose($r:ident: bool, $q:ident: bool) -> Turn $body:block) => {
        verus! {
            $t
            spec fn selection($r: bool, $q: bool) -> Turn $body
            fn choose($r: bool, $q: bool) -> (out: Turn)
                ensures out == selection($r, $q),
                    (out == Turn::Root) <==> $r,
                    (out == Turn::Park) <==> (!$r && !$q),
                    (out == Turn::Task) <==> (!$r && $q),
            $body
        }
    }
}
define_turn!(checked);

verus! {
// Exclusive queue access is assumed until the selected operation commits.
spec fn remainder<T>(root:bool, q:Seq<T>) -> Seq<T> {
    if selection(root, q.len()>0) == Turn::Task {
        q.drop_first()
    } else { q }
}

proof fn fifo_turn<T>(root:bool, q:Seq<T>)
    ensures
        root ==> remainder(root, q) == q,
        selection(root, q.len()>0) == Turn::Task ==>
            q.len() > 0 && seq![q[0]] + remainder(root,q) == q,
        selection(root, q.len()>0) == Turn::Park ==> q.len() == 0 && !root,
{
    if !root && q.len() > 0 {
        assert(seq![q[0]] + q.drop_first() =~= q);
    }
}
}
fn main() {}

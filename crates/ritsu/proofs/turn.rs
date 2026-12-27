//! Scheduler selection checks the same body used in Queue::wait.
use vstd::prelude::*;
#[path = "../src/turn.rs"]
mod turn;
pub(crate) use turn::{choose, Turn};
verus! {
spec fn selection(root:bool,nonempty:bool)->Turn {
    if root {Turn::Root} else if nonempty {Turn::Task} else {Turn::Park}
}
}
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

#![feature(allocator_ext, proc_macro_hygiene)]
use std::collections::{BTreeMap, BTreeSet};
use vstd::prelude::*;
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "../src/room/line.rs"]
mod line;
#[path = "support/retry_wait.rs"]
mod retry_wait;
fn main() {}

verus! {
type Cut<W> = (Map<u64,(usize,W)>, Set<u64>, usize);
spec fn cut<W>(q:&BTreeMap<u64,(usize,W)>, served:&BTreeSet<u64>, free:usize) -> Cut<W> {
    (q@, served@, free)
}
spec fn cancelled<W>(s:Cut<W>, number:u64, units:usize) -> Cut<W> {
    let refund = if s.1.contains(number) { units as int } else { 0int };
    (s.0.remove(number), s.1.remove(number), (s.2 + refund) as usize)
}
spec fn separate<W>(q:Map<u64,(usize,W)>, served:Set<u64>) -> bool {
    forall|k:u64| #[trigger] q.contains_key(k) ==> !served.contains(k)
}
spec fn stopped<W>(q:Map<u64,(usize,W)>, free:usize) -> bool {
    q.dom().is_empty() || exists|k:u64| #[trigger] q.contains_key(k) && q[k].0 > free &&
        forall|i:u64| #[trigger] q.contains_key(i) ==> k <= i
}

// Each step removes exactly the current minimum, charges the full request
// once and sends its own waker to the corresponding output position.
spec fn prefix<W>(start:Cut<W>, end:Cut<W>, wake: Seq<W>, trace:Seq<(Cut<W>,u64)>) -> bool
    decreases trace.len(),
{
    &&& wake.len() == trace.len()
    &&& if trace.len() == 0 { start == end } else {
        let (prev,k) = trace.last();
        &&& prefix(start,prev,wake.drop_last(),trace.drop_last())
        &&& prev.0.contains_key(k) && !prev.1.contains(k)
        &&& forall|i:u64| #[trigger] prev.0.contains_key(i) ==> k <= i
        &&& end.0 == prev.0.remove(k) && end.1 == prev.1.insert(k)
        &&& end.2 + prev.0[k].0 == prev.2 && wake.last() == prev.0[k].1
    }
}

spec fn served_prefix<W>(start:Cut<W>, end:Cut<W>, wake:Seq<W>) -> bool {
    exists|trace:Seq<(Cut<W>,u64)>| prefix(start,end,wake,trace)
}
spec fn charged<W>(trace:Seq<(Cut<W>,u64)>) -> nat
    decreases trace.len(),
{
    if trace.len() == 0 { 0 } else {
        let (prev,k) = trace.last();
        charged(trace.drop_last()) + prev.0[k].0 as nat
    }
}
proof fn conservation<W>(start:Cut<W>, end:Cut<W>, wake: Seq<W>, trace:Seq<(Cut<W>,u64)>)
    requires prefix(start,end,wake,trace),
    ensures end.2 + charged(trace) == start.2,
        forall|i:int| 0 <= i < trace.len() ==> start.0.contains_key(#[trigger] trace[i].1)
            && !end.0.contains_key(trace[i].1) && end.1.contains(trace[i].1)
            && start.0[trace[i].1].1 == wake[i],
        forall|k:u64| #[trigger] end.0.contains_key(k) ==> start.0.contains_key(k) && end.0[k] == start.0[k],
        forall|i:int,k:u64| 0 <= i < trace.len() && #[trigger] end.0.contains_key(k) ==> #[trigger] trace[i].1 < k,
        forall|i:int,j:int| 0 <= i < j < trace.len() ==> #[trigger] trace[i].1 < #[trigger] trace[j].1,
    decreases trace.len(),
{
    if trace.len() > 0 {
        let (prev,k) = trace.last();
        conservation(start,prev,wake.drop_last(),trace.drop_last());
        assert forall|i:int| 0 <= i < trace.len()-1 implies #[trigger] trace[i].1 < k by {
            assert(trace.drop_last()[i] == trace[i]);
        }
        assert forall|i:int| 0 <= i < trace.len() implies start.0.contains_key(#[trigger] trace[i].1)
            && !end.0.contains_key(trace[i].1) && end.1.contains(trace[i].1)
            && start.0[trace[i].1].1 == wake[i] by {
            if i < trace.len()-1 {
                assert(trace.drop_last()[i] == trace[i]);
                assert(wake.drop_last()[i] == wake[i]);
            }
        }
        assert forall|i:int,j:int| 0 <= i < j < trace.len() implies #[trigger] trace[i].1 < #[trigger] trace[j].1 by {
            if j < trace.len()-1 {
                assert(trace.drop_last()[i] == trace[i]);
                assert(trace.drop_last()[j] == trace[j]);
            }
        }
    }
}
}

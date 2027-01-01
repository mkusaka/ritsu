#![feature(allocator_ext, proc_macro_hygiene)]
use std::collections::{BTreeMap, BTreeSet};
use vstd::{prelude::*, std_specs::btree::{btree_map_wf, btree_set_wf}};
use verus_state_machines_macros::tokenized_state_machine;
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "../../ritsu/src/core/room/line.rs"]
mod line;
#[path = "support/handoff.rs"]
mod handoff;
fn main() {}

verus! {
// One served ticket. The room keeps the flag and the caller holds the receipt.
tokenized_state_machine! { grant {
    fields {
        #[sharding(variable)]
        pub served: bool,
        #[sharding(option)]
        pub receipt: Option<u64>,
    }
    #[invariant]
    pub fn outstanding(&self) -> bool { self.served == self.receipt.is_some() }
    init! {
        reserve(id: u64) {
            init served = true;
            init receipt = Some(id);
        }
    }
    transition! {
        redeem(id: u64) {
            remove receipt -= Some(id);
            assert pre.served;
            update served = false;
        }
    }
    #[inductive(reserve)]
    fn reserve_inv(post: Self, id: u64) {}
    #[inductive(redeem)]
    fn redeem_inv(pre: Self, post: Self, id: u64) {}
}}

// No membership premise: a matching outstanding receipt implies membership.
fn redeem_once(s: &mut BTreeSet<u64>, id: u64, Tracked(instance): Tracked<grant::Instance>,
    Tracked(flag): Tracked<grant::served>, Tracked(receipt): Tracked<grant::receipt>)
    requires btree_set_wf(old(s)), flag.value() == old(s)@.contains(id),
        flag.instance_id() == instance.id(), receipt.instance_id() == instance.id(),
        receipt.value() == id,
    ensures final(s)@ == old(s)@.remove(id),
{
    let first = line::claim(s, id);
    proof {
        let tracked mut flag = flag;
        instance.redeem(id, &mut flag, receipt);
        assert(first);
        assert(flag.value() == s@.contains(id));
    }
    let again = line::claim(s, id);
    assert(!again);
}
}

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
spec fn owed<W>(s: Cut<W>, target: u64) -> Set<u64> {
    s.0.dom().filter(|k: u64| k <= target)
}

// A positive refund on the open, unit-seat line pays a nonempty prefix.
// A ticket that does not yet get the seat has strictly fewer predecessors.
fn refund<W>(waiting: &mut BTreeMap<u64, (usize, W)>, served: &mut BTreeSet<u64>,
    free: &mut usize, units: usize, Ghost(target): Ghost<u64>) -> (wake: Vec<W>)
    requires btree_map_wf(old(waiting)), btree_set_wf(old(served)),
        separate(old(waiting)@, old(served)@), old(waiting)@.contains_key(target),
        *old(free) + units <= usize::MAX, units > 0,
        forall|k:u64| #[trigger] old(waiting)@.contains_key(k) && k <= target ==> old(waiting)@[k].0 == 1,
    ensures final(served)@.contains(target) || (
        final(waiting)@.contains_key(target) &&
        owed(cut(final(waiting),final(served),*final(free)),target).len() <
        owed(cut(old(waiting),old(served),*old(free)),target).len()),
{
    let wake = line::release(waiting, served, free, units);
    proof {
        let start = (old(waiting)@, old(served)@, (*old(free) + units) as usize);
        let end = cut(waiting, served, *free);
        let trace = choose|trace: Seq<(Cut<W>,u64)>| prefix(start,end,wake@,trace);
        if trace.len() == 0 {
            assert(start == end);
            assert(!stopped(end.0,end.2)) by {
                if stopped(end.0,end.2) && !end.0.dom().is_empty() {
                    let head = choose|k:u64| #[trigger] end.0.contains_key(k) && end.0[k].0 > end.2 &&
                        forall|i:u64| #[trigger] end.0.contains_key(i) ==> k <= i;
                    assert(head <= target);
                }
            }
            assert(false);
        }
        conservation(start,end,wake@,trace);
        covering(start,end,wake@,trace,target);
        if !end.1.contains(target) {
            assert(end.0.contains_key(target));
            let k = trace[0].1;
            assert(k < target);
            let a = owed(start,target);
            let b = owed(end,target);
            assert(b.insert(k).subset_of(a));
            assert(a.subset_of(start.0.dom()));
            vstd::set_lib::lemma_len_subset(a,start.0.dom());
            vstd::set_lib::lemma_len_subset(b.insert(k),a);
            assert(!b.contains(k));
            assert(b.insert(k).len() == b.len() + 1);
        }
    }
    wake
}

proof fn covering<W>(start: Cut<W>, end: Cut<W>, wake: Seq<W>, trace: Seq<(Cut<W>,u64)>, target: u64)
    requires prefix(start,end,wake,trace), start.0.contains_key(target),
    ensures end.0.contains_key(target) || end.1.contains(target),
    decreases trace.len(),
{
    if trace.len() > 0 {
        let (prev,k) = trace.last();
        covering(start,prev,wake.drop_last(),trace.drop_last(),target);
    }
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

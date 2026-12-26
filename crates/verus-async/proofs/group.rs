// The live subset may span two workers. Completed children are already absent.
// Dropping TaskGroup requests cancellation. These postconditions hold after
// the workers actually discharge every selected reservation.
include!("stealing.rs");

verus! {

spec fn cleaned(s: Inbox, group: Set<Job>) -> Inbox {
    Inbox {
        held: s.held.difference(group),
        queued: s.queued.difference(group),
        live: s.held.difference(group).len(),
        ..s
    }
}

// Any first completion has the same final projection, including when the
// first job was still in a closed inbox and never polled.
proof fn first(s: Inbox, group: Set<Job>, j: Job)
    requires group.contains(j),
    ensures
        cleaned(remove(s, j), group.remove(j)) == cleaned(s, group),
        !s.held.contains(j) && !s.queued.contains(j) ==>
            cleaned(s, group.remove(j)) == cleaned(s, group),
{
    assert(remove(s, j).held.difference(group.remove(j)) =~= s.held.difference(group));
    assert(remove(s, j).queued.difference(group.remove(j)) =~= s.queued.difference(group));
    if !s.held.contains(j) && !s.queued.contains(j) {
        assert(s.held.difference(group.remove(j)) =~= s.held.difference(group));
        assert(s.queued.difference(group.remove(j)) =~= s.queued.difference(group));
    }
}

proof fn cleanup(a: Inbox, b: Inbox, group: Set<Job>, cap: nat)
    requires valid(a, cap), valid(b, cap), a.held.disjoint(b.held),
        group.subset_of(a.held.union(b.held)),
    ensures ({
        let x = cleaned(a, group);
        let y = cleaned(b, group);
        &&& valid(x, cap) && valid(y, cap) && x.held.disjoint(y.held)
        &&& x.live + y.live + group.len() == a.live + b.live
        &&& x.held.disjoint(group) && y.held.disjoint(group)
        &&& x.queued.disjoint(group) && y.queued.disjoint(group)
    }),
    decreases group.len(),
{
    if group.len() == 0 {
        assert(a.held.difference(group) =~= a.held);
        assert(b.held.difference(group) =~= b.held);
        assert(a.queued.difference(group) =~= a.queued);
        assert(b.queued.difference(group) =~= b.queued);
    } else {
        let j = group.choose();
        assert(group.contains(j));
        first(a, group, j);
        first(b, group, j);
        if a.held.contains(j) {
            release(a, j, cap);
            assert(!b.held.contains(j) && !b.queued.contains(j));
            assert(group.remove(j).subset_of(remove(a, j).held.union(b.held)));
            cleanup(remove(a, j), b, group.remove(j), cap);
        } else {
            assert(b.held.contains(j) && !a.queued.contains(j));
            release(b, j, cap);
            assert(group.remove(j).subset_of(a.held.union(remove(b, j).held)));
            cleanup(a, remove(b, j), group.remove(j), cap);
        }
    }
}
}
